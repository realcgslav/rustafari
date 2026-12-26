//! PDF files, read and painted in a process of their own.
//!
//! A PDF comes from strangers, and the format is large enough for every reader to have had holes and endless loops in it.
//! So the browser never looks into one. It starts itself once more, like for films, and that process closes itself in
//! the same sandbox: it can compute and talk to the browser, and nothing else. A file that is too much for it ends that
//! process and shows a page that couldn't be drawn. When nobody reads, the process is gone and so is its memory.
//!
//! `hayro-interpret` takes the file apart. What it finds is painted by `rf-render`, like everything else.

#![forbid(unsafe_code)]

mod early;
mod images;
mod links;
mod mend;
mod order;
mod paint;
mod reader;
pub mod serve;
mod tags;
mod text;
mod wire;

pub use early::join;
pub use reader::{Fetch, MOST, News, PROGRAM, Reader, Rest, Trouble};
pub use wire::{Book, Line, Link, Place, Sheet, Target, View, Word};

/// The argument that turns the program into a reader of PDF files.
pub const ARGUMENT: &str = "--pdf";

/// Becomes a reader when the program was started as one. Has to come first in `main` of every program that shows pages.
pub fn serve_if_asked() {
    if std::env::args().nth(1).as_deref() == Some(ARGUMENT) {
        serve::serve();
    }
}
