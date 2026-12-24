//! Ruch strony między klatkami: przesuwa czas, podmienia style w gotowym układzie i mówi, kiedy znów się obudzić.

use super::Page;
use rf_css::motion::Handle;
use rf_script::Note;
use std::time::{Duration, Instant};

/// Zegar strony bez skryptów. Ze skryptami czas podaje ich środowisko, żeby zgadzał się z `performance.now()`.
pub(super) struct Clock {
    start: Instant,
    /// O ile milisekund przesunął czas zrzut strony.
    ahead: f64,
}

impl Default for Clock {
    fn default() -> Clock {
        Clock { start: Instant::now(), ahead: 0.0 }
    }
}

impl Page {
    fn clock(&self) -> f64 {
        let scripted = self.live.as_ref().and_then(|l| l.clock());
        scripted.unwrap_or_else(|| self.clock.start.elapsed().as_secs_f64() * 1e3 + self.clock.ahead)
    }

    /// Za ile obraz zmieni się od samego upływu czasu. `None`, gdy nic się nie rusza.
    pub fn moves_in(&self) -> Option<Duration> {
        let m = self.motion.borrow();
        let wait = if m.has_events() { 0.0 } else { m.next()? - self.clock() };
        // Bardzo odległą chwilę i tak poprzedzi jakieś inne przebudzenie.
        Some(Duration::from_secs_f64(wait.clamp(0.0, 1e7) / 1e3))
    }

    /// Za ile milisekund skończy się ruch, na który warto poczekać ze zrzutem.
    pub(super) fn resting(&self, within: Duration) -> Option<f64> {
        self.motion.borrow().rest(within.as_secs_f64() * 1e3)
    }

    /// Przesuwa stronę bez skryptów na koniec skończonych animacji.
    pub(super) fn skip(&mut self, within: Duration) {
        for _ in 0..4 {
            let Some(rest) = self.resting(within) else { break };
            self.clock.ahead += rest;
            self.animate();
        }
    }

    /// Przesuwa ruch do bieżącej chwili.
    pub(super) fn animate(&mut self) {
        let now = self.clock();
        let motion: Handle = self.motion.clone();
        let changes = motion.borrow_mut().tick(now);
        self.shift(changes);
        let events = motion.borrow_mut().take_events();
        if let Some(l) = &mut self.live {
            l.notes.extend(events.into_iter().map(Note::Motion));
        }
    }

    /// Podmienia style w układzie. Zmiana, która rusza układ albo potomków, idzie zwykłą drogą.
    fn shift(&mut self, changes: Vec<rf_css::motion::Change>) {
        if changes.is_empty() || self.dirty {
            return;
        }
        let Some((tree, _)) = &mut self.view else { return };
        let left = rf_layout::swap(tree, &changes);
        self.repaint |= left.len() < changes.len();
        self.restyle.extend(left);
    }
}
