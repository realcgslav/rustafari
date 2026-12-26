//! A picture that changes many times a second. Another thread puts pictures in, and the page paints the last one.

use crate::{
    photo,
    scene::{Picture, Pixels, Scene},
};
use rf_layout::Natural;
use std::{
    any::Any,
    cell::RefCell,
    collections::VecDeque,
    rc::Rc,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

/// Pixels that lie in memory lent to us, so they are only ever copied out.
pub trait Rows: Send + Sync {
    /// Copies a part of row `y` that begins at `x`.
    fn row(&self, x: usize, y: usize, out: &mut [u32]);

    /// Whatever else whoever shows the window can use in place of the pixels.
    fn source(&self) -> Option<Arc<dyn Any + Send + Sync>> {
        None
    }
}

/// What [`Still::aside`] says when it isn't a colour, which would have no transparency: that the film is painted, or that its place is
/// left as it is, for the window or for the system.
pub(crate) const SHOWN: u32 = 0;
pub(crate) const LEFT: u32 = 1;
pub(crate) const APART: u32 = 2;

/// One picture of a film.
pub struct Still {
    pub w: u32,
    pub h: u32,
    /// Its place in the film, in microseconds.
    pub time: i64,
    /// Gone once we have the pixels ourselves.
    lent: Mutex<Option<Arc<dyn Rows>>>,
    own: OnceLock<Arc<Pixels>>,
    /// Whether it has ever been painted.
    seen: AtomicBool,
    /// Not painted now, but left out or replaced by one colour.
    pub(crate) aside: AtomicU32,
    /// See [`Film::direct`].
    direct: Arc<AtomicBool>,
}

impl Still {
    /// See [`Rows::source`].
    pub fn source(&self) -> Option<Arc<dyn Any + Send + Sync>> {
        self.lent.lock().unwrap().as_ref()?.source()
    }

    /// Whoever shows the window says whether it could show this film by itself.
    pub fn set_direct(&self, on: bool) {
        self.direct.store(on, Ordering::Relaxed);
    }

    pub fn is_direct(&self) -> bool {
        self.direct.load(Ordering::Relaxed)
    }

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

/// How late a picture may be before one that nobody has seen yet gives way to it. Pictures come a little early, and together that is
/// longer than a frame of the screen, so those that come unevenly are still shown one after another.
const LATE: Duration = Duration::from_millis(40);
/// The most pictures that wait, because the decoder needs their memory.
const QUEUE: usize = 3;

#[derive(Default)]
struct Reel {
    now: Option<Arc<Still>>,
    /// The pictures after it and when they are due.
    next: VecDeque<(Instant, Arc<Still>)>,
}

#[derive(Default)]
pub struct Film {
    reel: Mutex<Reel>,
    /// The size in which it was last painted, in pixels of the screen.
    painted: AtomicU64,
    /// Whether a picture has come that nobody has painted yet.
    fresh: AtomicBool,
    /// Whether the window can show the film without its pixels, because nothing lies on it.
    direct: Arc<AtomicBool>,
    /// How many times another picture has taken the place of the last one.
    turns: AtomicU64,
    /// Pictures that gave way to the next one before they were painted: since the last painting, and all that should have been seen.
    passed: AtomicU64,
    missed: AtomicU64,
}

impl Film {
    /// Takes a picture to be shown when it is `due`, or at once and instead of all that wait.
    pub fn show(&self, (w, h): (u32, u32), time: i64, due: Option<Instant>, rows: Arc<dyn Rows>) {
        let new = Arc::new(Still { w, h, time, lent: Mutex::new(Some(rows)), own: OnceLock::new(), seen: AtomicBool::new(false), aside: AtomicU32::new(SHOWN), direct: self.direct.clone() });
        let mut reel = self.reel.lock().unwrap();
        let mut gone = vec![];
        match due.filter(|_| reel.now.is_some()) {
            Some(due) => {
                reel.next.push_back((due, new));
                if reel.next.len() > QUEUE {
                    gone.extend(self.step(&mut reel));
                }
            }
            None => {
                gone.extend(reel.next.drain(..).map(|n| n.1));
                gone.extend(reel.now.replace(new));
                self.turns.fetch_add(1, Ordering::Relaxed);
            }
        }
        drop(reel);
        self.fresh.store(true, Ordering::Relaxed);
        // Whoever has lent them does something when they come back.
        drop(gone);
    }

    /// Goes on to the next picture and gives back the last one.
    fn step(&self, reel: &mut Reel) -> Option<Arc<Still>> {
        let (_, next) = reel.next.pop_front()?;
        let old = reel.now.replace(next)?;
        self.turns.fetch_add(1, Ordering::Relaxed);
        self.passed.fetch_add(!old.seen.load(Ordering::Relaxed) as u64, Ordering::Relaxed);
        Some(old)
    }

    /// Chooses the picture for a frame that is made `now`. One that nobody
    /// has seen yet gives way only when the next one is late. Where nobody looks, the newest one counts.
    pub fn turn(&self, now: Instant, watched: bool) {
        let mut reel = self.reel.lock().unwrap();
        let mut gone = vec![];
        while let Some(&(due, _)) = reel.next.front() {
            let seen = reel.now.as_ref().is_none_or(|p| p.seen.load(Ordering::Relaxed));
            if watched && !seen && due + LATE > now {
                break;
            }
            gone.extend(self.step(&mut reel));
        }
        drop(reel);
        drop(gone);
    }

    /// The number of the picture, so whoever remembers the last one knows whether this is another.
    pub fn turns(&self) -> u64 {
        self.turns.load(Ordering::Relaxed)
    }

    /// Whether a picture waits for its turn.
    pub fn waits(&self) -> bool {
        !self.reel.lock().unwrap().next.is_empty()
    }

    /// Copies the picture and gives the lent memory back, wherever the picture still is.
    pub fn keep(&self) {
        let waiting = std::mem::take(&mut self.reel.lock().unwrap().next);
        drop(waiting);
        if let Some(p) = self.still() {
            p.pixels();
            let lent = p.lent.lock().unwrap().take();
            drop(lent);
            if self.direct() {
                self.fresh.store(true, Ordering::Relaxed);
            }
        }
    }

    pub fn still(&self) -> Option<Arc<Still>> {
        self.reel.lock().unwrap().now.clone()
    }

    /// Whether the window can show the film without its pixels.
    pub fn direct(&self) -> bool {
        self.direct.load(Ordering::Relaxed)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn film(due: impl Iterator<Item = u64>, start: Instant) -> Film {
        let f = Film::default();
        due.for_each(|ms| f.show((1, 1), ms as i64, Some(start + Duration::from_millis(ms)), Arc::new(Pixels { w: 1, h: 1, data: vec![0] })));
        f
    }

    /// Two pictures that came between two frames are shown in this one and the next.
    #[test]
    fn uneven_pictures_all_get_a_frame() {
        let start = Instant::now();
        let f = film([0, 17].into_iter(), start);
        let at = |ms| {
            f.turn(start + Duration::from_millis(ms), true);
            f.paint(1.0, 1.0).unwrap().time
        };
        assert_eq!((at(20), at(37), f.missed(), f.waits()), (0, 17, 0, false));
    }

    #[test]
    fn a_slow_page_misses_pictures_and_says_so() {
        let start = Instant::now();
        let f = film([0, 17, 33, 50].into_iter(), start);
        f.turn(start + Duration::from_millis(95), true);
        assert_eq!((f.paint(1.0, 1.0).unwrap().time, f.missed()), (50, 3));
        // The same again while nobody was looking.
        let f = film([0, 17, 33, 50].into_iter(), start);
        f.turn(start + Duration::from_millis(95), true);
        f.forgive();
        assert_eq!((f.paint(1.0, 1.0).unwrap().time, f.missed()), (50, 0));
    }

    #[test]
    fn where_nobody_looks_the_newest_picture_counts() {
        let start = Instant::now();
        let f = film([0, 17, 33].into_iter(), start);
        f.turn(start, false);
        assert_eq!((f.still().unwrap().time, f.turns()), (33, 3));
    }

    /// The decoder needs the memory of its pictures, so only a few wait for a page that paints nothing.
    #[test]
    fn a_page_that_stands_still_keeps_few_pictures() {
        let f = film((0..60).map(|i| i * 17), Instant::now());
        assert_eq!(f.reel.lock().unwrap().next.len(), QUEUE);
    }
}
