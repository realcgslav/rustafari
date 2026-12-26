//! The browser's side: a thread that asks the closed process and keeps an eye on it.

use crate::wire::{self, Answer, Ask, Book, Look, Sheet, View};
use rf_render::Pixels;
use rf_text::Fonts;
use std::{
    cell::RefCell,
    collections::VecDeque,
    io::{self, Read},
    os::{fd::OwnedFd, unix::net::UnixStream},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock},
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
}

#[derive(Default)]
struct State {
    draw: VecDeque<View>,
    read: VecDeque<u32>,
    news: Vec<News>,
    child: Option<Child>,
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
    data: Arc<[u8]>,
    /// Works from the first question on.
    work: Mutex<Option<Work>>,
}

impl Reader {
    /// Opens the file, which takes a moment, so not on the thread that paints.
    pub fn open(data: Arc<[u8]>) -> Result<(Reader, Book), Trouble> {
        let shared = Arc::new(Shared { state: Mutex::default(), moved: Condvar::new() });
        let mut work = Work { shared: shared.clone(), data: data.clone(), line: None };
        let book = work.open()?;
        Ok((Reader { shared, data, work: Mutex::new(Some(work)) }, book))
    }

    /// Starts to answer. `news` is called from another thread whenever [`Reader::news`] has something.
    pub fn start(&self, news: impl Fn() + Send + 'static) {
        if let Some(work) = self.work.lock().unwrap().take() {
            _ = std::thread::Builder::new().name("pdf".into()).spawn(move || work.run(news));
        }
    }

    /// The file as it came.
    pub fn data(&self) -> &Arc<[u8]> {
        &self.data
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
}

struct Work {
    shared: Arc<Shared>,
    data: Arc<[u8]>,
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
            if let Some(job) = s.draw.pop_front().map(Job::Draw).or_else(|| s.read.pop_front().map(Job::Read)) {
                return Some(job);
            }
            if self.line.is_none() {
                s = shared.moved.wait(s).unwrap();
                continue;
            }
            let (back, time) = shared.moved.wait_timeout(s, REST).unwrap();
            s = back;
            if time.timed_out() && s.draw.is_empty() && s.read.is_empty() {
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

    /// Starts the process and gives it the file.
    fn open(&mut self) -> Result<Book, Trouble> {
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
        let sent = wire::open(&self.data, &mut &line);
        self.line = Some(line);
        let answer = if sent.is_ok() { self.hear() } else { None };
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
