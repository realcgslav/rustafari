//! Noticing connections that died without a word: after sleep, after a change of network, behind a router that forgot them.
//!
//! An answer may be silent for as long as it likes, so silence alone means nothing. The system asks the other side by
//! itself whether it is still there.

use std::{
    net::TcpStream,
    time::{Duration, Instant, SystemTime},
};

/// How long a connection may be silent before the system asks, and how often it asks again. The numbers of Chrome.
#[cfg(target_os = "linux")]
const ASK: Duration = Duration::from_secs(45);
#[cfg(target_os = "linux")]
const AGAIN: Duration = Duration::from_secs(10);
/// What was sent and nobody confirms for so long is lost, and the connection with it.
#[cfg(target_os = "linux")]
const LOST: u32 = 30_000;

/// Makes the system watch over a connection. Without it the connection still works, so a refusal is not an error.
#[cfg(target_os = "linux")]
pub fn watch(sock: &TcpStream) {
    use rustix::net::sockopt;
    _ = sockopt::set_tcp_keepidle(sock, ASK);
    _ = sockopt::set_tcp_keepintvl(sock, AGAIN);
    _ = sockopt::set_tcp_user_timeout(sock, LOST);
    _ = sockopt::set_socket_keepalive(sock, true);
}

#[cfg(not(target_os = "linux"))]
pub fn watch(_: &TcpStream) {}

/// A moment, with the time that the computer has slept since then counted in, which `Instant` leaves out.
#[derive(Clone, Copy)]
pub struct Moment {
    pub at: Instant,
    wall: SystemTime,
}

impl Moment {
    pub fn now() -> Moment {
        Moment { at: Instant::now(), wall: SystemTime::now() }
    }

    /// A moment before the computer went to sleep for `time`: only the clock on the wall has moved.
    #[cfg(test)]
    pub fn ago(time: Duration) -> Moment {
        Moment { at: Instant::now(), wall: SystemTime::now() - time }
    }

    /// A clock set forward by hand looks like sleep, which costs only a needless question.
    pub fn elapsed(&self) -> Duration {
        self.at.elapsed().max(self.wall.elapsed().unwrap_or_default())
    }
}
