//! The browser's side: a thread that asks the closed process and keeps an eye on it.

use crate::wire::{self, Answer, Ask, Book, Look, Sheet, View};
use rf_render::Pixels;
use rf_text::Fonts;
use std::{
    cell::RefCell,
    collections::VecDeque,
    io::{self, Read},
    ops::Range,
    os::{fd::OwnedFd, unix::net::UnixStream},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, Weak},
    time::{Duration, Instant},
};

/// The most pixels in one picture.
pub const MOST: u32 = 16 << 20;
/// A page that takes longer than this is given up.
const LIMIT: Duration = Duration::from_secs(20);
/// After so long without a question the process goes away with all it has remembered.
const REST: Duration = Duration::from_secs(20);

/// The program to start and its arguments, when it isn't this one. Tests need it.
pub static PROGRAM: OnceLock<(PathBuf, Vec<String>)> = OnceLock::new();

/// At most so many questions to the server for the first page, each for several parts.
const ROUNDS: usize = 12;

/// Fetches parts of a file.
pub type Fetch<'a> = dyn FnMut(&[Range<usize>]) -> Option<Vec<Vec<u8>>> + 'a;

/// Why a file can't be shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    Broken,
    /// It needs a password.
    Locked,
    /// There is no sandbox to open it in.
    Unsafe,
}

pub enum News {
    Sheet(u32, Sheet),
    /// `None` for a page that couldn't be drawn.
    Picture(View, Option<Arc<Pixels>>),
    /// The rest of a file that was opened early has come, or it never will.
    Whole(Result<Book, Trouble>),
}

#[derive(Default)]
struct State {
    draw: VecDeque<View>,
    read: VecDeque<u32>,
    news: Vec<News>,
    child: Option<Child>,
    /// The whole file, and whether it is still to be opened. `Some(None)` when it won't come.
    whole: Option<Option<Arc<[u8]>>>,
    fresh: bool,
    over: bool,
}

struct Shared {
    state: Mutex<State>,
    moved: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// Ends the process.
    fn stop(&self) {
        let child = self.lock().child.take();
        if let Some(mut c) = child {
            _ = c.kill();
            _ = c.wait();
        }
    }
}

/// An open PDF file. When it is dropped, so is everything behind it.
pub struct Reader {
    shared: Arc<Shared>,
    /// Works from the first question on.
    work: Mutex<Option<Work>>,
}

impl Reader {
    /// Opens the file, which takes a moment, so not on the thread that paints.
    pub fn open(data: Arc<[u8]>) -> Result<(Reader, Book), Trouble> {
        let (reader, mut work) = Reader::new();
        reader.shared.lock().whole = Some(Some(data));
        let book = work.open()?;
        Ok((reader.with(work), book))
    }

    fn new() -> (Reader, Work) {
        let shared = Arc::new(Shared { state: Mutex::default(), moved: Condvar::new() });
        (Reader { shared: shared.clone(), work: Mutex::default() }, Work { shared, line: None })
    }

    fn with(self, work: Work) -> Reader {
        *self.work.lock().unwrap() = Some(work);
        self
    }

    /// Opens a file of which only the first page can be shown so far. Every page of the book has the size of the first one, and
    /// only that one may be asked for until [`News::Whole`]. Nothing when it has to come whole.
    pub fn early(len: usize, first: &[Range<usize>], fetch: &mut Fetch) -> Option<(Reader, Book)> {
        let (reader, mut work) = Reader::new();
        let book = work.early(len, first, fetch);
        if book.is_none() {
            work.end();
        }
        Some((reader.with(work), book?))
    }

    /// Where the rest of the file goes when it has come.
    pub fn rest(&self) -> Rest {
        Rest(Arc::downgrade(&self.shared))
    }

    /// Starts to answer. `news` is called from another thread whenever [`Reader::news`] has something.
    pub fn start(&self, news: impl Fn() + Send + 'static) {
        if let Some(work) = self.work.lock().unwrap().take() {
            _ = std::thread::Builder::new().name("pdf".into()).spawn(move || work.run(news));
        }
    }

    /// The file as it came.
    pub fn data(&self) -> Option<Arc<[u8]>> {
        self.shared.lock().whole.clone()?
    }

    /// Replaces what waits to be painted, the most urgent first. What nobody wants any more is never painted.
    pub fn draw(&self, views: impl IntoIterator<Item = View>) {
        self.shared.lock().draw = views.into_iter().collect();
        self.shared.moved.notify_all();
    }

    /// Asks for the text of these pages.
    pub fn read(&self, pages: impl IntoIterator<Item = u32>) {
        self.shared.lock().read.extend(pages);
        self.shared.moved.notify_all();
    }

    pub fn news(&self) -> Vec<News> {
        std::mem::take(&mut self.shared.lock().news)
    }

    /// The number of the process, while there is one.
    pub fn process(&self) -> Option<u32> {
        self.shared.lock().child.as_ref().map(Child::id)
    }
}

/// The other end of a file that was opened early.
pub struct Rest(Weak<Shared>);

impl Rest {
    /// Hands over the whole file, or says that it won't come.
    pub fn come(self, data: Option<Arc<[u8]>>) {
        if let Some(s) = self.0.upgrade() {
            let mut state = s.lock();
            (state.whole, state.fresh) = (Some(data), true);
            drop(state);
            s.moved.notify_all();
        }
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.shared.lock().over = true;
        self.shared.stop();
        self.shared.moved.notify_all();
    }
}

/// Reads until a moment in time, however slowly the bytes come.
struct Timed<'a>(&'a UnixStream, Instant);

impl Read for Timed<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let left = self.1.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.0.set_read_timeout(Some(left))?;
        self.0.read(out)
    }
}

enum Job {
    Draw(View),
    Read(u32),
    Whole,
}

struct Work {
    shared: Arc<Shared>,
    line: Option<UnixStream>,
}

thread_local! {
    /// Fonts of the system, once a file has asked for one.
    static FONTS: RefCell<Option<Fonts>> = const { RefCell::new(None) };
}

impl Work {
    fn run(mut self, tell: impl Fn()) {
        while let Some(job) = self.next() {
            let news = match job {
                Job::Draw(v) => {
                    let n = v.part[2] as usize * v.part[3] as usize;
                    let px = match self.ask(&Ask::Draw(v)) {
                        Some(Answer::Drawn(px)) if px.len() == n => Some(Arc::new(Pixels { w: v.part[2], h: v.part[3], data: px })),
                        _ => None,
                    };
                    News::Picture(v, px)
                }
                Job::Whole => {
                    self.end();
                    News::Whole(self.open())
                }
                Job::Read(n) => News::Sheet(n, if let Some(Answer::Read(s)) = self.ask(&Ask::Read(n)) { s } else { Sheet::default() }),
            };
            self.shared.lock().news.push(news);
            tell();
        }
        self.shared.stop();
    }

    /// Waits for something to do.
    fn next(&mut self) -> Option<Job> {
        let shared = self.shared.clone();
        let mut s = shared.lock();
        loop {
            if s.over {
                return None;
            }
            // The first page is painted before the rest is looked at.
            if s.fresh && s.draw.is_empty() {
                s.fresh = false;
                return Some(Job::Whole);
            }
            if let Some(job) = s.draw.pop_front().map(Job::Draw).or_else(|| s.read.pop_front().map(Job::Read)) {
                return Some(job);
            }
            // Half a file couldn't be opened again.
            if self.line.is_none() || s.whole.is_none() {
                s = shared.moved.wait(s).unwrap();
                continue;
            }
            let (back, time) = shared.moved.wait_timeout(s, REST).unwrap();
            s = back;
            if time.timed_out() && !s.fresh && s.draw.is_empty() && s.read.is_empty() {
                drop(s);
                self.end();
                s = shared.lock();
            }
        }
    }

    fn end(&mut self) {
        self.line = None;
        FONTS.take();
        self.shared.stop();
    }

    /// Starts the process.
    fn begin(&mut self) -> Result<(), Trouble> {
        let line = self.start().map_err(|_| Trouble::Unsafe)?;
        let until = Instant::now() + LIMIT;
        match Answer::read(&mut Timed(&line, until)) {
            Ok(Answer::Hello(true)) => {}
            _ => {
                self.end();
                return Err(Trouble::Unsafe);
            }
        }
        _ = line.set_write_timeout(Some(LIMIT));
        self.line = Some(line);
        Ok(())
    }

    fn early(&mut self, len: usize, first: &[Range<usize>], fetch: &mut Fetch) -> Option<Book> {
        self.begin().ok()?;
        Ask::Begin(u32::try_from(len).ok()?).send(&mut self.line.as_ref()?).ok()?;
        let mut wanted = first.to_vec();
        for _ in 0..ROUNDS {
            for (r, d) in wanted.iter().zip(fetch(&wanted)?) {
                Ask::Put(r.start as u32, d).send(&mut self.line.as_ref()?).ok()?;
            }
            Ask::Try.send(&mut self.line.as_ref()?).ok()?;
            match self.hear()? {
                Answer::Opened(Some(Some(book))) if !book.pages.is_empty() => return Some(book),
                // The process may say anything, so the browser sees to it that these are parts of this file.
                Answer::Missing(m) if !m.is_empty() => wanted = m.into_iter().map(|(a, b)| a as usize..(b as usize).min(len)).filter(|r| r.start < r.end).collect(),
                _ => return None,
            }
            if wanted.is_empty() {
                return None;
            }
        }
        None
    }

    /// Starts the process and gives it the file.
    fn open(&mut self) -> Result<Book, Trouble> {
        let data = self.shared.lock().whole.clone().flatten().ok_or(Trouble::Broken)?;
        self.begin()?;
        let sent = self.line.as_ref().map(|mut l| wire::open(&data, &mut l));
        let answer = if matches!(sent, Some(Ok(()))) { self.hear() } else { None };
        let why = match answer {
            Some(Answer::Opened(Some(Some(book)))) if !book.pages.is_empty() => return Ok(book),
            Some(Answer::Opened(Some(None))) => Trouble::Locked,
            _ => Trouble::Broken,
        };
        self.end();
        Err(why)
    }

    fn start(&self) -> io::Result<UnixStream> {
        let (ours, theirs) = UnixStream::pair()?;
        // The file this process was started from, even if a newer version has replaced it since.
        let (path, args) = PROGRAM.get().cloned().unwrap_or_else(|| ("/proc/self/exe".into(), vec![crate::ARGUMENT.into()]));
        let quiet = std::env::var_os("RUSTAFARI_TRACE").is_none();
        let mut c = Command::new(path);
        // Nothing about the user, not even the environment, goes into the sandbox.
        c.args(args).env_clear().envs(std::env::vars_os().filter(|v| v.0 == "LD_LIBRARY_PATH"));
        c.stdin(OwnedFd::from(theirs)).stdout(Stdio::null()).stderr(if quiet { Stdio::null() } else { Stdio::inherit() });
        let mut s = self.shared.lock();
        if s.over {
            return Err(io::ErrorKind::Interrupted.into());
        }
        s.child = Some(c.spawn()?);
        Ok(ours)
    }

    /// The answer to a question, or nothing when the file is too much for the process, which is then replaced.
    fn ask(&mut self, q: &Ask) -> Option<Answer> {
        if self.line.is_none() {
            self.open().ok()?;
        }
        let sent = q.send(&mut self.line.as_ref()?).is_ok();
        let answer = if sent { self.hear() } else { None };
        if answer.is_none() {
            self.end();
        }
        answer
    }

    fn hear(&mut self) -> Option<Answer> {
        let until = Instant::now() + LIMIT;
        loop {
            match Answer::read(&mut Timed(self.line.as_ref()?, until)).ok()? {
                Answer::Font { name, look } => {
                    let font = Self::font(&name, look);
                    Ask::Font(font).send(&mut self.line.as_ref()?).ok()?;
                }
                a => return Some(a),
            }
        }
    }

    fn font(name: &str, look: Look) -> Option<(Vec<u8>, u32)> {
        let usual = if look.mono { "Courier New" } else if look.serif { "Times New Roman" } else { "Arial" };
        let weight = if look.bold { 700 } else { 400 };
        FONTS.with_borrow_mut(|f| f.get_or_insert_with(Fonts::system).file(&[name, usual], weight, look.italic))
    }
}
