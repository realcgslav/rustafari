//! The reader's side: a closed process that answers one question after another about one file.

use crate::{
    early::Early,
    links,
    paint::{self, Memory, Painter},
    text::Scribe,
    wire::{Answer, Ask, Book, Look, PAGES, Sheet, View},
};
use hayro_interpret::{
    Context, InterpreterCache, InterpreterSettings, TransformExt,
    font::{FallbackFontQuery, FontData, FontQuery, StandardFont},
    hayro_syntax::{LoadPdfError, Pdf, page::Page},
    interpret_page,
    kurbo::{Affine, Rect},
};
use std::{
    io,
    os::{fd::AsFd, unix::net::UnixStream},
    sync::{Arc, Mutex},
};

/// Nested pages are walked by functions that call themselves.
const STACK: usize = 64 << 20;

/// Answers until the browser hangs up.
pub fn serve() -> ! {
    // The end of the socket is how the browser says goodbye.
    let done = std::thread::Builder::new().stack_size(STACK).spawn(run).map(|t| t.join());
    if let Ok(Ok(Err(e))) = &done
        && e.kind() != io::ErrorKind::UnexpectedEof
    {
        eprintln!("the reader stops: {e}");
    }
    std::process::exit(0)
}

fn run() -> io::Result<()> {
    let alone = rf_media::decoder::drop_files();
    let line = UnixStream::from(io::stdin().as_fd().try_clone_to_owned()?);
    // From here on nothing outside can be touched, and nothing of the file has been looked at yet.
    let closed = alone && rf_media::decoder::close_in(0);
    Answer::Hello(closed).send(&mut &line)?;
    // Without walls nothing is read.
    if !closed {
        return Ok(());
    }
    let line = Arc::new(Mutex::new(line));
    let data = match hear(&line)? {
        Ask::Open(data) => data,
        Ask::Begin(len) => return begin(len as usize, &line),
        _ => return Err(io::ErrorKind::InvalidData.into()),
    };
    match Pdf::new(data) {
        Ok(pdf) => answer(&pdf, pdf.pages().iter().map(|p| p.render_dimensions()).collect(), &line),
        Err(LoadPdfError::Decryption(_)) => say(&line, Answer::Opened(Some(None))),
        Err(LoadPdfError::Invalid) => say(&line, Answer::Opened(None)),
    }
}

/// A file that comes in parts, until its first page can be painted. For the others the browser opens the whole file anew.
fn begin(len: usize, line: &Arc<Mutex<UnixStream>>) -> io::Result<()> {
    let mut early = Early::new(len);
    loop {
        match hear(line)? {
            Ask::Put(at, d) => early.put(at as usize, &d),
            Ask::Try => match early.open() {
                // The other sizes are a guess, and mostly a good one.
                Ok((pdf, count)) => return answer(&pdf, vec![pdf.pages()[0].render_dimensions(); count.clamp(1, PAGES)], line),
                Err(m) => say(line, Answer::Missing(m.iter().map(|r| (r.start as u32, r.end as u32)).collect()))?,
            },
            _ => return Err(io::ErrorKind::InvalidData.into()),
        }
    }
}

fn hear(line: &Mutex<UnixStream>) -> io::Result<Ask> {
    Ask::read(&mut *line.lock().unwrap())
}

fn say(line: &Mutex<UnixStream>, a: Answer) -> io::Result<()> {
    a.send(&mut *line.lock().unwrap())
}

/// Asks the browser for a font of the system. Its own copies of the basic fonts have no Polish letters, but they are always there.
fn font(line: &Mutex<UnixStream>, q: &FontQuery) -> Option<(FontData, u32)> {
    let (name, own, look) = match q {
        // Pictures for letters. What a system has under these names differs too much.
        FontQuery::Standard(s @ (StandardFont::Symbol | StandardFont::ZapfDingBats)) => return Some(s.get_font_data()),
        FontQuery::Standard(s) => {
            let n = s.postscript_name();
            let look = Look { serif: n.starts_with("Times"), mono: n.starts_with("Courier"), bold: n.contains("Bold"), italic: n.contains("Italic") || n.contains("Oblique") };
            (n.split('-').next().unwrap_or(n).to_owned(), *s, look)
        }
        FontQuery::Fallback(f) => (family(f), f.pick_standard_font(), Look { serif: f.is_serif, mono: f.is_fixed_pitch, bold: f.is_bold || f.font_weight >= 600, italic: f.is_italic }),
    };
    let asked = say(line, Answer::Font { name, look }).and_then(|_| hear(line));
    match asked {
        Ok(Ask::Font(Some((data, index)))) => Some((Arc::new(data), index)),
        _ => Some(own.get_font_data()),
    }
}

/// The name of a family: `ArialMT,Bold` and `Arial-BoldMT` are both `Arial`, and `TimesNewRomanPSMT` has spaces.
fn family(f: &FallbackFontQuery) -> String {
    let name = f.font_family.as_ref().or(f.post_script_name.as_ref()).or(f.font_name.as_ref()).map_or("", |s| s);
    let name = name.split([',', '-']).next().unwrap_or_default();
    let name = name.strip_suffix("PSMT").or(name.strip_suffix("MT")).or(name.strip_suffix("PS")).unwrap_or(name);
    let mut out = String::new();
    for c in name.chars() {
        if c.is_uppercase() && out.ends_with(char::is_lowercase) {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

fn answer(pdf: &Pdf, sizes: Vec<(f32, f32)>, line: &Arc<Mutex<UnixStream>>) -> io::Result<()> {
    let pages = pdf.pages();
    let title = pdf.metadata().title.as_deref().map(links::words).unwrap_or_default();
    say(line, Answer::Opened(Some(Some(Book { title, pages: sizes }))))?;
    let (cache, memory, mut places) = (InterpreterCache::new(), Memory::default(), None);
    let fonts = line.clone();
    let settings = InterpreterSettings { font_resolver: Arc::new(move |q| font(&fonts, q)), ..InterpreterSettings::default() };
    loop {
        match hear(line)? {
            Ask::Read(n) => {
                let mut sheet = Sheet::default();
                if let Some(page) = pages.get(n as usize) {
                    let (size, m) = (page.render_dimensions(), page.initial_transform(true).to_kurbo());
                    let mut scribe = Scribe::new(size, crate::tags::order(pdf, page));
                    interpret_page(page, &mut Context::new(m, Rect::new(0.0, 0.0, size.0 as f64, size.1 as f64), &cache, page.xref(), settings.clone()), &mut scribe);
                    sheet = Sheet { lines: scribe.finish(), links: places.get_or_insert_with(|| links::Links::new(pdf)).of(page) };
                }
                say(line, Answer::Read(sheet))?;
            }
            Ask::Draw(view) => {
                let part = view.part.map(|v| v as i32);
                let px = match pages.get(view.page as usize) {
                    Some(page) => draw(page, view, part, &memory, &cache, &settings),
                    None => vec![!0; part[2] as usize * part[3] as usize],
                };
                say(line, Answer::Drawn(px))?;
            }
            _ => return Err(io::ErrorKind::InvalidData.into()),
        }
    }
}

fn draw<'a>(page: &Page<'a>, view: View, part: [i32; 4], memory: &Memory, cache: &InterpreterCache<'a>, settings: &InterpreterSettings) -> Vec<u32> {
    let (w, h) = page.render_dimensions();
    let m = Affine::scale_non_uniform(view.full.0 as f64 / w as f64, view.full.1 as f64 / h as f64) * page.initial_transform(true).to_kurbo();
    let [x, y, w, h] = part.map(f64::from);
    let mut p = Painter::new(memory, part);
    paint::clip_to_page(&mut p, page.intersected_crop_box(), m);
    interpret_page(page, &mut Context::new(m, Rect::new(x, y, x + w, y + h), cache, page.xref(), settings.clone()), &mut p);
    p.finish()
}

