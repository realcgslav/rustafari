//! A timeline of loading a page: `RUSTAFARI_TRACE=1` prints to standard error what happened and how long it took.

use std::{sync::OnceLock, time::Instant};

/// Notes that something which began at `since` has just ended. `None` marks a single moment. Costs one check when tracing is off.
pub fn trace(since: Option<Instant>, what: impl FnOnce() -> String) {
    static START: OnceLock<Option<Instant>> = OnceLock::new();
    if let Some(start) = START.get_or_init(|| std::env::var_os("RUSTAFARI_TRACE").map(|_| Instant::now())) {
        let took = since.map_or(String::new(), |s| format!("{:.1}", s.elapsed().as_secs_f64() * 1e3));
        eprintln!("{:8.1} {took:>8} {}", start.elapsed().as_secs_f64() * 1e3, what());
    }
}
