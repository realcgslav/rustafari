//! Threads that help with a picture.
//!
//! Whoever starts them has to wait for the last one, also for one that has not begun yet. On a computer busy with something
//! else a helper may wait for a processor longer than the whole picture takes, so their number follows from how it went before.

use std::{
    cell::Cell,
    time::{Duration, Instant},
};

/// More threads than that wait for the memory and not for the processor.
const MOST: usize = 5;
/// So many pictures without waiting bring one helper back.
const CALM: usize = 8;

#[derive(Clone, Copy)]
struct Crew {
    helpers: usize,
    calm: usize,
}

thread_local!(static CREW: Cell<Crew> = const { Cell::new(Crew { helpers: MOST, calm: 0 }) });

impl Crew {
    /// `own`: how long the first thread worked, `late`: how long it then waited for the others.
    fn after(self, own: Duration, late: Duration) -> Crew {
        if late > own + Duration::from_millis(1) {
            Crew { helpers: self.helpers / 2, calm: 0 }
        } else if self.calm + 1 < CALM {
            Crew { calm: self.calm + 1, ..self }
        } else {
            Crew { helpers: (self.helpers + 1).min(MOST), calm: 0 }
        }
    }
}

/// Runs `work` on this thread and on as many others as pay off. Each of them takes parts of the work until there are none.
pub(crate) fn work_together(work: impl Fn() + Sync) {
    let crew = CREW.get();
    let helpers = crew.helpers.min(std::thread::available_parallelism().map_or(1, |n| n.get()) - 1);
    let start = Instant::now();
    let own = std::thread::scope(|s| {
        (0..helpers).for_each(|_| drop(s.spawn(&work)));
        work();
        start.elapsed()
    });
    CREW.set(crew.after(own, start.elapsed() - own));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers_that_come_late_are_sent_away_and_come_back() {
        let ms = Duration::from_millis;
        let mut c = Crew { helpers: MOST, calm: 0 };
        // The last part of the work always ends a little later.
        for _ in 0..100 {
            c = c.after(ms(2), ms(2));
        }
        assert_eq!(c.helpers, MOST);
        for _ in 0..3 {
            c = c.after(ms(2), ms(30));
        }
        assert_eq!(c.helpers, 0);
        for _ in 0..MOST * CALM {
            c = c.after(ms(10), ms(0));
        }
        assert_eq!(c.helpers, MOST);
    }
}
