//! Wspólny limit pamięci na odpowiedzi, które właśnie przychodzą i się rozpakowują.

use crate::{
    cancel::Cancel,
    http::{MAX_BODY, TIMEOUT},
};
use std::{
    io,
    sync::{Arc, Condvar, Mutex},
    time::Instant,
};

pub(crate) const LIMIT: usize = 2 * MAX_BODY as usize;
/// Początek każdej odpowiedzi się nie liczy, więc duże obrazy nie zatrzymują stylów ani małych plików.
pub(crate) const FREE: usize = 256 << 10;

#[derive(Default)]
pub struct Budget {
    used: Mutex<usize>,
    freed: Condvar,
}

impl Budget {
    /// Wykonuje `f`, a gdy zabraknie miejsca, zwalnia wszystko, czeka i próbuje od nowa. Czekający niczego nie
    /// trzyma, więc odpowiedzi nie zablokują się nawzajem. `once` oznacza pracę, której nie wolno powtórzyć:
    /// ta nie czeka, tylko przekracza limit.
    pub fn run<T>(self: &Arc<Self>, once: bool, cancel: &Cancel, mut f: impl FnMut(&mut Share) -> io::Result<T>) -> io::Result<T> {
        let mut share = self.share(once);
        loop {
            let done = f(&mut share);
            if share.short == 0 {
                return done;
            }
            let need = share.short;
            drop(share);
            self.wait(need, cancel)?;
            share = self.share(once);
            share.held = need;
        }
    }

    fn wait(&self, need: usize, cancel: &Cancel) -> io::Result<()> {
        let start = Instant::now();
        let mut used = self.used.lock().unwrap();
        while *used > 0 && *used + need > LIMIT {
            cancel.check()?;
            let left = TIMEOUT.checked_sub(start.elapsed()).ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "too much data at once"))?;
            used = self.freed.wait_timeout(used, left).unwrap().0;
        }
        *used += need;
        Ok(())
    }

    pub fn share(self: &Arc<Self>, once: bool) -> Share {
        Share { budget: self.clone(), size: 0, held: 0, short: 0, once }
    }
}

/// Część limitu zajęta przez jedno żądanie.
pub struct Share {
    budget: Arc<Budget>,
    /// Ile danych już jest i ile z limitu to zajmuje.
    size: usize,
    held: usize,
    /// Ile trzeba mieć, żeby spróbować ponownie. Zero, gdy miejsca nie zabrakło.
    short: usize,
    once: bool,
}

impl Share {
    /// Dolicza `more` bajtów. `whole` to zapowiedziany rozmiar odpowiedzi, jeśli jest znany.
    pub fn grow(&mut self, more: usize, whole: Option<usize>) -> bool {
        self.size += more;
        let need = self.size.saturating_sub(FREE);
        if need > self.held {
            let mut used = self.budget.used.lock().unwrap();
            let others = *used - self.held;
            // Jedyna duża odpowiedź ma tylko własny limit rozmiaru.
            if !self.once && others > 0 && others + need > LIMIT {
                self.short = whole.unwrap_or(0).max(self.size * 2).min(LIMIT);
                return false;
            }
            *used = others + need;
            self.held = need;
        }
        true
    }

    /// Oddaje cały udział, na przykład strumieniowi, który dalej sam go powiększa.
    pub fn take(&mut self) -> Share {
        let empty = self.budget.share(self.once);
        std::mem::replace(self, empty)
    }

    /// Żądanie zaczyna się od nowa na innym połączeniu.
    pub fn restart(&mut self) {
        self.size = 0;
    }
}

impl Drop for Share {
    fn drop(&mut self) {
        *self.budget.used.lock().unwrap() -= self.held;
        self.budget.freed.notify_all();
    }
}

pub fn full() -> io::Error {
    io::Error::new(io::ErrorKind::OutOfMemory, "too much data at once")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };

    #[test]
    fn duze_odpowiedzi_czekaja_na_siebie() {
        let (b, cancel) = (Arc::new(Budget::default()), Cancel::default());
        let (top, tries) = (AtomicUsize::new(0), AtomicUsize::new(0));
        std::thread::scope(|t| {
            for _ in 0..8 {
                t.spawn(|| {
                    b.run(false, &cancel, |s| {
                        tries.fetch_add(1, Ordering::Relaxed);
                        for _ in 0..60 {
                            if !s.grow(1 << 20, Some(60 << 20)) {
                                return Err(full());
                            }
                            top.fetch_max(*b.used.lock().unwrap(), Ordering::Relaxed);
                            std::thread::sleep(Duration::from_millis(1));
                        }
                        Ok(())
                    })
                    .unwrap()
                });
            }
        });
        assert!(top.into_inner() <= LIMIT);
        assert!(tries.into_inner() <= 16, "po odczekaniu miejsce jest już zajęte na zapas");
        assert_eq!(*b.used.lock().unwrap(), 0);
    }

    #[test]
    fn male_i_niepowtarzalne_nie_czekaja() {
        let (b, cancel) = (Arc::new(Budget::default()), Cancel::default());
        let grow = |s: &mut Share, n| if s.grow(n, None) { Ok(()) } else { Err(full()) };
        b.run(false, &cancel, |big| {
            // Jedyna odpowiedź może przekroczyć limit.
            grow(big, LIMIT + FREE)?;
            b.run(false, &cancel, |s| grow(s, FREE))?;
            b.run(true, &cancel, |s| grow(s, 9 << 20))?;
            assert!(!b.share(false).grow(FREE + 1, None));
            cancel.cancel();
            assert!(b.run(false, &cancel, |s| grow(s, 9 << 20)).is_err(), "przerwane żądanie nie czeka");
            Ok(())
        })
        .unwrap();
        assert_eq!(*b.used.lock().unwrap(), 0);
    }
}
