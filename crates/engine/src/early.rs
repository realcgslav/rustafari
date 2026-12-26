//! The first page of a long PDF file, while the rest is still on its way. The download runs from the start to the end as for any
//! file, and next to it a few parts are asked for that the first page needs, wherever they lie.

use crate::{download, page::paper::Opened};
use rf_net::{Cancel, Client, Request, Response, Sink, Url};
use rf_pdf::{Reader, Rest, join};
use std::{
    io,
    ops::Range,
    sync::{Arc, Condvar, Mutex, MutexGuard},
};

/// Shorter files are here before the parts would be.
const LONG: usize = 512 << 10;
/// The network takes no longer ones into memory.
const MOST: usize = 64 << 20;
/// What the first page needs in any case: the start, and the end with the table of what is where.
const HEAD: usize = 64 << 10;
const TAIL: usize = 32 << 10;
/// The most requests at once.
const LINES: usize = 6;

#[derive(Default)]
struct State {
    data: Vec<u8>,
    over: bool,
    /// Takes the rest, once the first page has been handed over.
    rest: Option<Rest>,
}

pub(crate) struct Coming {
    state: Mutex<State>,
    moved: Condvar,
    len: usize,
    /// Of the parts alone.
    cancel: Cancel,
}

/// The parts of an answer that say which version of the file it is.
fn version(headers: &[(String, String)]) -> Option<String> {
    let get = |name: &str| headers.iter().find(|h| h.0.eq_ignore_ascii_case(name)).map(|h| h.1.trim().to_owned());
    // A weak tag stands for files that only mean the same.
    get("etag").filter(|t| !t.starts_with("W/")).or_else(|| get("last-modified"))
}

/// The length of a long PDF file from a server that gives out parts of it, and what to ask them with.
pub(crate) fn begins(url: &Url, status: u16, headers: &[(String, String)]) -> Option<(usize, String)> {
    let get = |name: &str| headers.iter().find(|h| h.0.eq_ignore_ascii_case(name)).map(|h| h.1.trim());
    let whole = url.is_http() && status == 200 && get("content-type").is_some_and(download::is_pdf);
    let parts = get("accept-ranges").is_some_and(|r| r.eq_ignore_ascii_case("bytes")) && get("content-encoding").is_none_or(|e| e.eq_ignore_ascii_case("identity"));
    let len = get("content-length").filter(|_| whole && parts)?.parse().ok().filter(|l| (LONG..=MOST).contains(l))?;
    Some((len, version(headers)?))
}

impl Coming {
    pub fn new(len: usize) -> Arc<Coming> {
        Arc::new(Coming { state: Mutex::default(), moved: Condvar::new(), len, cancel: Cancel::default() })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// Opens the file as soon as its first page is here, and hands it over unless all of it has come before that.
    pub fn open(&self, client: &Client, request: &Request, version: &str, show: impl FnOnce(Opened)) {
        let first = [0..HEAD, self.len - TAIL..self.len];
        let Some(o) = Reader::early(self.len, &first, &mut |parts| self.fetch(client, request, version, parts)) else { return };
        let mut s = self.lock();
        if !s.over {
            s.rest = Some(o.0.rest());
            show(Ok(Box::new(o)));
        }
    }

    /// Brings parts of the file, from the download if they have come by now.
    fn fetch(&self, client: &Client, request: &Request, version: &str, parts: &[Range<usize>]) -> Option<Vec<Vec<u8>>> {
        let mut asked = parts.iter().filter(|p| p.end > HEAD.max(self.lock().data.len())).cloned().collect();
        let mut near = TAIL;
        while { asked = join(asked, near); asked.len() > LINES } {
            near *= 2;
        }
        // Most of the file is no part, and the download brings it as fast.
        if asked.iter().map(|r| r.len()).sum::<usize>() > self.len / 2 {
            return None;
        }
        let got: Vec<Vec<u8>> = std::thread::scope(|s| {
            let ask = |r: &Range<usize>| {
                let r = r.clone();
                s.spawn(move || self.ask(client, request.clone(), version, r))
            };
            let lines: Vec<_> = asked.iter().map(ask).collect();
            lines.into_iter().map(|l| l.join().ok()?).collect::<Option<_>>()
        })?;
        parts.iter().map(|p| {
            if let Some(i) = asked.iter().position(|a| a.start <= p.start && p.end <= a.end) {
                return Some(got[i][p.start - asked[i].start..p.end - asked[i].start].to_vec());
            }
            let mut s = self.lock();
            while s.data.len() < p.end && !s.over {
                s = self.moved.wait(s).unwrap();
            }
            s.data.get(p.clone()).map(<[u8]>::to_vec)
        }).collect()
    }

    fn ask(&self, client: &Client, mut request: Request, version: &str, r: Range<usize>) -> Option<Vec<u8>> {
        request.headers.extend([("Range", format!("bytes={}-{}", r.start, r.end - 1)), ("If-Range", version.into()), ("Accept-Encoding", "identity".into())].map(|(n, v)| (n.into(), v)));
        // Whatever isn't a part would be all of the file once more.
        let answer = client.save(request, &self.cancel, &mut |_, status, _| (status != 206).then(|| Sink::File(Box::new(Shut)))).ok()?;
        let told = answer.header("content-range")?.strip_prefix("bytes")?.trim();
        (told == format!("{}-{}/{}", r.start, r.end - 1, self.len) && answer.body.len() == r.len()).then(|| answer.body.to_vec())
    }

    /// The download is over. Returns the answer with the whole file, unless its page is on the screen already.
    pub fn finish(&self, r: Result<Response, String>) -> Option<Result<Response, String>> {
        let mut s = self.lock();
        s.over = true;
        self.cancel.cancel();
        self.moved.notify_all();
        let data = std::mem::take(&mut s.data);
        let whole = r.is_ok() && data.len() == self.len;
        match s.rest.take() {
            Some(rest) => {
                rest.come(whole.then(|| data.into()));
                None
            }
            None => Some(r.map(|r| Response { body: data.into(), ..r })),
        }
    }
}

/// Where the download goes.
pub(crate) struct Inflow(pub Arc<Coming>);

impl io::Write for Inflow {
    fn write(&mut self, d: &[u8]) -> io::Result<usize> {
        let mut s = self.0.lock();
        if s.data.len() + d.len() > self.0.len {
            return Err(io::Error::other("more than the server has promised"));
        }
        s.data.extend_from_slice(d);
        self.0.moved.notify_all();
        Ok(d.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct Shut;

impl io::Write for Shut {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::other("not a part"))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
