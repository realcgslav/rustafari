//! The content of an answer that a script reads while it is still coming. The network writes it in one thread and the
//! script takes it in another, so a long answer never has to be in memory whole.

use crate::messages::{Inbox, Mail, lock};
use rf_net::{News, Outbox, Response};
use std::{
    collections::VecDeque,
    io,
    sync::{Arc, Condvar, Mutex, PoisonError},
    time::Duration,
};

/// More than that doesn't wait for a script that reads slowly. The server has to wait then.
const AHEAD: usize = 16 << 20;
/// The most that a script gets in one piece.
const WHOLE: usize = 128 << 20;

#[derive(Default)]
struct State {
    /// The answer without its content, until the script gets it.
    head: Option<Response>,
    data: Vec<u8>,
    /// Everything came, or the connection broke.
    end: Option<bool>,
    /// The script waits for the next bytes.
    hungry: bool,
    /// The script wants all of it at once.
    whole: bool,
    /// Nobody will read it.
    closed: bool,
}

pub struct Flow {
    id: u64,
    inbox: Arc<Inbox>,
    state: Mutex<State>,
    space: Condvar,
}

impl Flow {
    pub(crate) fn new(id: u64, inbox: Arc<Inbox>) -> Arc<Flow> {
        Arc::new(Flow { id, inbox, state: Mutex::default(), space: Condvar::new() })
    }

    /// The answer began. From now on its content goes to [`Flow::write`].
    pub fn begin(&self, head: Response) {
        lock(&self.state).head = Some(head);
        self.inbox.put(Mail::Flow(self.id));
    }

    /// Adds bytes. Waits while the script has too many of them, and fails when nobody wants them or after `over`.
    pub fn write(&self, bytes: &[u8], over: impl Fn() -> bool) -> io::Result<()> {
        let mut s = lock(&self.state);
        while !s.closed && !s.whole && s.data.len() >= AHEAD {
            if over() {
                return Err(io::Error::other("cancelled"));
            }
            s = self.space.wait_timeout(s, Duration::from_millis(500)).unwrap_or_else(PoisonError::into_inner).0;
        }
        if s.closed || s.data.len() + bytes.len() > WHOLE {
            return Err(io::Error::other("nobody reads the response"));
        }
        s.data.extend_from_slice(bytes);
        if s.hungry && !s.whole {
            s.hungry = false;
            drop(s);
            self.inbox.put(Mail::Flow(self.id));
        }
        Ok(())
    }
}

/// What a script got from a flow.
pub(crate) enum Sip {
    Bytes(Vec<u8>),
    End,
    Broken,
}

/// The end of a flow that a script holds. Without it the answer is given up.
pub(crate) struct Tap(pub Arc<Flow>);

impl Tap {
    /// The answer, if it began. When all of it has come, its content is inside.
    pub fn head(&self) -> Option<(Response, bool)> {
        let mut s = lock(&self.0.state);
        let mut r = s.head.take()?;
        let done = s.end == Some(true);
        if done {
            r.body = std::mem::take(&mut s.data).into();
        }
        Some((r, done))
    }
    pub fn finish(&self, ok: bool) {
        lock(&self.0.state).end = Some(ok);
    }
    /// The next bytes, or with `whole` all of them. `None` means that they have yet to come, and there will be mail.
    pub fn take(&self, whole: bool) -> Option<Sip> {
        let mut s = lock(&self.0.state);
        s.whole |= whole;
        let sip = match s.end {
            Some(false) if whole || s.data.is_empty() => Some(Sip::Broken),
            Some(true) if s.data.is_empty() && !whole => Some(Sip::End),
            None if whole || s.data.is_empty() => None,
            _ => Some(Sip::Bytes(std::mem::take(&mut s.data))),
        };
        s.hungry = sip.is_none();
        drop(s);
        self.0.space.notify_all();
        sip
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        let mut s = lock(&self.0.state);
        s.closed = true;
        s.data = Vec::new();
        drop(s);
        self.0.space.notify_all();
    }
}

/// A WebSocket between a script and the thread that talks with the server. What the script sends goes to `outbox`.
pub struct Wire {
    id: u64,
    inbox: Arc<Inbox>,
    pub outbox: Outbox,
    heard: Mutex<Heard>,
    space: Condvar,
}

#[derive(Default)]
struct Heard {
    news: VecDeque<News>,
    /// How long the messages in `news` are together.
    size: usize,
    /// The script has gone.
    closed: bool,
}

fn length(n: &News) -> usize {
    match n {
        News::Text(s) => s.len(),
        News::Binary(b) => b.len(),
        _ => 0,
    }
}

impl Wire {
    pub(crate) fn new(id: u64, inbox: Arc<Inbox>) -> Arc<Wire> {
        Arc::new(Wire { id, inbox, outbox: Outbox::default(), heard: Mutex::default(), space: Condvar::new() })
    }

    /// Passes news on to the script. Waits while the script has too much of it, so the server has to wait too, and
    /// returns `false` when nobody wants it or after `over`.
    pub fn hear(&self, n: News, over: impl Fn() -> bool) -> bool {
        let mut h = lock(&self.heard);
        while !h.closed && h.size >= AHEAD {
            if over() {
                return false;
            }
            h = self.space.wait_timeout(h, Duration::from_millis(500)).unwrap_or_else(PoisonError::into_inner).0;
        }
        h.size += length(&n);
        h.news.push_back(n);
        let (first, open) = (h.news.len() == 1, !h.closed);
        drop(h);
        if first && open {
            self.inbox.put(Mail::Flow(self.id));
        }
        open
    }
}

/// The end of a WebSocket that a script holds. Without it the connection is closed.
pub(crate) struct Handset(pub Arc<Wire>);

impl Handset {
    /// The oldest news, and whether there is more.
    pub fn take(&self) -> Option<(News, bool)> {
        let mut h = lock(&self.0.heard);
        let n = h.news.pop_front()?;
        h.size -= length(&n);
        let more = !h.news.is_empty();
        drop(h);
        self.0.space.notify_all();
        Some((n, more))
    }
}

impl Drop for Handset {
    fn drop(&mut self) {
        *lock(&self.0.heard) = Heard { closed: true, ..Heard::default() };
        self.0.space.notify_all();
    }
}
