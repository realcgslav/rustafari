//! Przerywanie pobrań, na które nikt już nie czeka.

use std::{
    io,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

type Hook = Box<dyn Fn() + Send>;

/// Wspólny wyłącznik żądań, na przykład wszystkich z jednej strony.
#[derive(Default)]
pub struct Cancel {
    done: AtomicBool,
    /// Co zrobić, żeby czekający wątek zauważył przerwanie.
    hooks: Mutex<(u64, Vec<(u64, Hook)>)>,
}

/// Póki istnieje, przerwanie wywołuje podaną funkcję.
pub(crate) struct Watch<'a>(&'a Cancel, u64);

impl Cancel {
    /// Przerywa trwające żądania i nie dopuszcza następnych.
    pub fn cancel(&self) {
        self.done.store(true, Ordering::SeqCst);
        // Blokada trwa do końca, żeby nikt nie zdążył oddać zamykanego połączenia do ponownego użycia.
        self.hooks.lock().unwrap().1.drain(..).for_each(|h| h.1());
    }

    pub fn cancelled(&self) -> bool {
        self.done.load(Ordering::SeqCst)
    }

    pub(crate) fn check(&self) -> io::Result<()> {
        if self.cancelled() { Err(io::Error::other("przerwane")) } else { Ok(()) }
    }

    /// `wake` działa pod blokadą, więc strażnika nie wolno upuścić, trzymając to, na co `wake` czeka.
    pub(crate) fn watch(&self, wake: impl Fn() + Send + 'static) -> io::Result<Watch<'_>> {
        let mut h = self.hooks.lock().unwrap();
        self.check()?;
        h.0 += 1;
        let id = h.0;
        h.1.push((id, Box::new(wake)));
        Ok(Watch(self, id))
    }
}

impl Drop for Watch<'_> {
    fn drop(&mut self) {
        self.0.hooks.lock().unwrap().1.retain(|h| h.0 != self.1);
    }
}
