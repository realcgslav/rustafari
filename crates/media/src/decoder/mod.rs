//! Decoding in a process of its own.
//!
//! Decoders are large, written in C and fed by strangers, so none of them runs inside the browser. The browser starts
//! itself once more with [`serve`] instead of a window. That process loads the system's FFmpeg, closes itself in a
//! sandbox that leaves it only its two open files, and then turns packets into pictures and sound. When it crashes,
//! one film stops. When it ends, all the memory of the libraries is gone with it, so a page without a playing film pays
//! nothing.
//!
//! Commands and results go through a socket on its standard input. Pictures go through a file without a name in
//! memory, on its standard output.

mod ffmpeg;
mod paint;
mod sandbox;
mod serve;
mod wire;

pub use serve::serve;
pub use sandbox::{Mapped, close_in, drop_files};
pub use paint::Colours;
pub(crate) use paint::{Painter, Plane};
pub use wire::{Answer, Ask, Planar, SLOTS, SLOT};

use crate::demux::Codec;
use std::{
    fs::File,
    io,
    os::{fd::OwnedFd, unix::net::UnixStream},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::OnceLock,
    time::Duration,
};

/// The argument that turns the program into a decoder.
pub const ARGUMENT: &str = "--decoder";

/// Becomes a decoder when the program was started as one. Has to come first in `main` of every program that shows pages.
pub fn serve_if_asked() {
    if std::env::args().nth(1).as_deref() == Some(ARGUMENT) {
        serve();
    }
}

/// The program to start and its arguments, when it isn't this one. Tests need it.
pub static PROGRAM: OnceLock<(PathBuf, Vec<String>)> = OnceLock::new();

/// A running decoder.
pub struct Decoder {
    child: Child,
    pub asks: UnixStream,
    pub pictures: File,
    codecs: u32,
}

/// A file that exists only in memory and only as long as somebody has it open.
pub fn memory() -> io::Result<File> {
    static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = if std::path::Path::new("/dev/shm").is_dir() { PathBuf::from("/dev/shm") } else { std::env::temp_dir() };
    let path = dir.join(format!("rustafari-{}-{n}", std::process::id()));
    let mut options = File::options();
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.read(true).write(true).create_new(true).open(&path)?;
    std::fs::remove_file(path)?;
    Ok(file)
}

impl Decoder {
    pub fn start() -> io::Result<Decoder> {
        let (ours, theirs) = UnixStream::pair()?;
        let pictures = memory()?;
        // It takes no memory until something is written.
        pictures.set_len(SLOT * SLOTS as u64)?;
        // The file this process was started from, even if a newer version has replaced it since.
        let mut c = match PROGRAM.get() {
            Some((path, args)) => {
                let mut c = Command::new(path);
                c.args(args);
                c
            }
            None => {
                let mut c = Command::new("/proc/self/exe");
                c.arg(ARGUMENT);
                c
            }
        };
        let quiet = std::env::var_os("RUSTAFARI_TRACE").is_none();
        // Nothing about the user, not even the environment, goes into the sandbox.
        c.env_clear().envs(std::env::vars_os().filter(|v| v.0 == "LD_LIBRARY_PATH"));
        let mut child = c.stdin(OwnedFd::from(theirs)).stdout(pictures.try_clone()?).stderr(if quiet { Stdio::null() } else { Stdio::inherit() }).spawn()?;
        // It holds the other end of the socket, and only when that is closed do we notice a program that didn't start.
        drop(c);
        ours.set_read_timeout(Some(Duration::from_secs(10)))?;
        // It greets us once its libraries are loaded and its sandbox is closed.
        let hello = Answer::read(&mut &ours);
        let codecs = match hello {
            Ok(Answer::Hello { closed, codecs }) => {
                _ = TROUBLE.set(if !closed { Some("Films are off, because they can't be decoded safely here") } else if codecs == 0 { Some("FFmpeg is needed to play this") } else { None });
                *KNOWN.get_or_init(|| codecs)
            }
            other => {
                _ = child.kill();
                _ = child.wait();
                return Err(other.err().unwrap_or(io::ErrorKind::InvalidData.into()));
            }
        };
        ours.set_read_timeout(None)?;
        Ok(Decoder { child, asks: ours, pictures, codecs })
    }
}

impl Decoder {
    /// The number of its process.
    pub fn id(&self) -> u32 {
        self.child.id()
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        _ = self.child.kill();
        _ = self.child.wait();
    }
}

/// The codecs this system decodes, a bit for each. It doesn't change while the program runs.
static KNOWN: OnceLock<u32> = OnceLock::new();

/// Whether the system can decode this. The first question may start a decoder, later ones cost nothing.
pub fn supported(codec: Codec) -> bool {
    matches!(codec, Codec::Pcm(_)) || KNOWN.get().copied().unwrap_or_else(|| {
        let codecs = Decoder::start().map_or(0, |d| d.codecs);
        *KNOWN.get_or_init(|| codecs)
    }) >> wire::number(codec) & 1 == 1
}

/// The same answer without waiting. Until something has been played we assume the usual codecs are there: starting a decoder
/// for every page that only asks what we can play would cost more than being wrong on a system without FFmpeg.
pub fn likely(codec: Codec) -> bool {
    match KNOWN.get() {
        Some(_) => supported(codec),
        None => codec != Codec::Hevc,
    }
}

static TROUBLE: OnceLock<Option<&str>> = OnceLock::new();

/// Why nothing plays on this system, in words for the reader.
pub fn trouble() -> Option<&'static str> {
    TROUBLE.get().copied().unwrap_or((KNOWN.get() == Some(&0)).then_some("The decoder doesn't start"))
}
