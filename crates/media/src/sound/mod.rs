//! Sound that leaves the browser.
//!
//! A browser without a window is silent: only [`allow`], which the window calls, opens the way to the real device. Tests and
//! tools never call it, so they can't make a noise.

#[cfg(target_os = "linux")]
mod pulse;
mod stretch;

pub use stretch::Stretch;

use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

static ALLOWED: AtomicBool = AtomicBool::new(false);

/// From now on sound may be heard.
pub fn allow() {
    ALLOWED.store(true, Ordering::Relaxed);
}

pub fn allowed() -> bool {
    ALLOWED.load(Ordering::Relaxed)
}

/// Who gives samples to a [`Voice`].
pub trait Supply: Send + Sync {
    /// Puts up to `most` pairs of samples in `out`. The rest is asked for again when [`Voice::pump`] is called.
    fn take(&self, most: usize, out: &mut Vec<f32>);
    /// The device has just been asked when the last sample taken so far will be heard.
    fn asked(&self);
    /// Its answers, in the order of the questions.
    fn heard(&self, delay: Duration);
    /// The device is gone.
    fn lost(&self);
}

/// A stream of sound to the device.
pub trait Voice: Send + Sync {
    /// More samples are ready.
    fn pump(&self);
    /// Stops the sound at once, or goes on.
    fn pause(&self, on: bool);
    /// Throws away what hasn't been heard yet.
    fn flush(&self);
    fn close(&self);
}

/// Opens a stream of two channels. It starts paused.
pub fn open(rate: u32, supply: Arc<dyn Supply>) -> io::Result<Arc<dyn Voice>> {
    if !allowed() {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "sound is off"));
    }
    #[cfg(target_os = "linux")]
    return pulse::Stream::open(rate, supply);
    #[cfg(not(target_os = "linux"))]
    {
        _ = (rate, supply);
        Err(io::ErrorKind::Unsupported.into())
    }
}
