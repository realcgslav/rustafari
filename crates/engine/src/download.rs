//! Saving files from the network to the download folder.
//!
//! The content goes to disk piece by piece, into a `.part` file that gets its real name only at the end.
//! The browser never opens or runs a finished file.

use rf_net::{Cancel, Url, percent_decode};
use std::{
    fs::{File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

#[derive(Clone, PartialEq, Debug)]
pub enum State {
    Running,
    Done,
    Cancelled,
    Failed(String),
}

struct Inner {
    /// The name asked for by the page or the server, already cleaned.
    name: String,
    dir: PathBuf,
    part: Option<PathBuf>,
    /// The finished file.
    path: Option<PathBuf>,
    total: Option<u64>,
    state: State,
}

/// One download. A network thread runs it; the window only watches and can cancel it.
pub struct Download {
    pub url: Url,
    got: AtomicU64,
    pub(crate) cancel: Arc<Cancel>,
    inner: Mutex<Inner>,
}

type Headers = [(String, String)];

fn find<'a>(headers: &'a Headers, name: &str) -> Option<&'a str> {
    headers.iter().find(|h| h.0.eq_ignore_ascii_case(name)).map(|h| &*h.1)
}

impl Download {
    /// `name` comes from the `download` attribute. The server may give another.
    pub(crate) fn new(url: Url, name: Option<&str>, dir: &Path, cancel: Arc<Cancel>) -> Arc<Download> {
        let inner = Inner { name: name.map(clean).unwrap_or_default(), dir: dir.to_owned(), part: None, path: None, total: None, state: State::Running };
        Arc::new(Download { url, got: AtomicU64::new(0), cancel, inner: Mutex::new(inner) })
    }

    pub fn state(&self) -> State {
        self.inner.lock().unwrap().state.clone()
    }

    pub fn is_running(&self) -> bool {
        self.state() == State::Running
    }

    /// The name to show.
    pub fn name(&self) -> String {
        let i = self.inner.lock().unwrap();
        let own = i.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
        own.unwrap_or_else(|| if i.name.is_empty() { name_in(&self.url) } else { i.name.clone() })
    }

    pub fn path(&self) -> Option<PathBuf> {
        self.inner.lock().unwrap().path.clone()
    }

    /// How many bytes there are, and how many there will be if the server said so.
    pub fn progress(&self) -> (u64, Option<u64>) {
        (self.got.load(Ordering::Relaxed), self.inner.lock().unwrap().total)
    }

    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// Creates the temporary file once the headers are known. An error comes back on the first write.
    pub(crate) fn begin(self: &Arc<Self>, url: &Url, headers: &Headers) -> Box<dyn Write> {
        let mut i = self.inner.lock().unwrap();
        let told = find(headers, "content-disposition").and_then(told_name).map(|n| clean(&n)).filter(|n| !n.is_empty());
        let name = told.unwrap_or_else(|| if i.name.is_empty() { name_in(url) } else { std::mem::take(&mut i.name) });
        i.name = with_extension(name, find(headers, "content-type").unwrap_or_default());
        // The length is that of the content before unpacking.
        let packed = find(headers, "content-encoding").is_some_and(|e| !e.trim().eq_ignore_ascii_case("identity"));
        i.total = find(headers, "content-length").filter(|_| !packed).and_then(|l| l.trim().parse().ok());
        let made = std::fs::create_dir_all(&i.dir).and_then(|_| free(&i.dir, &i.name, ".part"));
        let file = made.map(|(file, path)| {
            i.part = Some(path);
            file
        });
        drop(i);
        Box::new(Meter { file: file.map_err(Some), to: self.clone() })
    }

    /// Ends the download: gives the file its name or cleans up after it.
    pub(crate) fn finish(&self, result: Result<(), String>) {
        let mut i = self.inner.lock().unwrap();
        let part = i.part.take();
        let done = result.and_then(|_| {
            let part = part.as_ref().ok_or("nothing to save")?;
            // An empty file claims the free name, so nobody else takes it before the real one replaces it.
            let (_, path) = free(&i.dir, &i.name, "").map_err(|e| e.to_string())?;
            std::fs::rename(part, &path).map_err(|e| {
                let _ = std::fs::remove_file(&path);
                e.to_string()
            })?;
            Ok(path)
        });
        i.state = match done {
            Ok(path) => {
                i.path = Some(path);
                State::Done
            }
            Err(e) => {
                part.iter().for_each(|p| drop(std::fs::remove_file(p)));
                match &i.state {
                    _ if self.cancel.cancelled() => State::Cancelled,
                    // A disk error says more than the connection it broke.
                    State::Failed(own) => State::Failed(own.clone()),
                    _ => State::Failed(e),
                }
            }
        };
    }

    /// Saves content the page already has.
    pub(crate) fn store(self: &Arc<Self>, kind: &str, data: &[u8]) {
        let mut out = self.begin(&self.url, &[("content-type".into(), kind.into()), ("content-length".into(), data.len().to_string())]);
        let done = out.write_all(data).map_err(|e| e.to_string());
        drop(out);
        self.finish(done);
    }
}

/// A file that counts the bytes written.
struct Meter {
    file: Result<File, Option<io::Error>>,
    to: Arc<Download>,
}

impl Write for Meter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let done = match &mut self.file {
            Ok(f) => f.write(data),
            Err(e) => Err(e.take().unwrap_or_else(|| io::ErrorKind::Other.into())),
        };
        match &done {
            Ok(n) => drop(self.to.got.fetch_add(*n as u64, Ordering::Relaxed)),
            Err(e) if e.kind() != io::ErrorKind::Interrupted => self.to.inner.lock().unwrap().state = State::Failed(e.to_string()),
            Err(_) => {}
        }
        done
    }

    fn flush(&mut self) -> io::Result<()> {
        match &mut self.file {
            Ok(f) => f.flush(),
            // An empty response writes nothing, so the error only comes out here.
            Err(_) => self.write(&[]).map(drop),
        }
    }
}

/// Creates a file under the first free name: `a.txt`, `a (1).txt` and so on. Never touches an existing one.
fn free(dir: &Path, name: &str, end: &str) -> io::Result<(File, PathBuf)> {
    let (stem, extension) = split(name);
    for n in 0..10_000 {
        let own = if n == 0 { name.to_owned() } else { format!("{stem} ({n}){extension}") };
        let path = dir.join(format!("{own}{end}"));
        if !end.is_empty() && dir.join(&own).symlink_metadata().is_ok() {
            continue;
        }
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(f) => return Ok((f, path)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// Splits a name into its start and the extension with the dot. `.tar.gz` is one extension.
fn split(name: &str) -> (&str, &str) {
    let Some(mut i) = name.rfind('.').filter(|&i| i > 0 && name.len() - i <= 16) else { return (name, "") };
    if name[..i].ends_with(".tar") && i > 4 {
        i -= 4;
    }
    name.split_at(i)
}

/// A safe file name: no path, no control characters and nothing Windows refuses. May come out empty.
fn clean(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).find(|p| !p.trim().is_empty()).unwrap_or_default();
    // Invisible characters and ones that change the writing direction can hide the real extension.
    let hidden = |c: char| c.is_control() || matches!(c, '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FEFF}' | '\u{FFFD}');
    let plain: String = last.chars().filter(|&c| !hidden(c)).map(|c| if "<>:\"|?*".contains(c) { '_' } else { c }).collect();
    let plain = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    // A leading dot would hide the file; a trailing one gets in the way on Windows.
    let plain = plain.trim_matches(|c: char| c == '.' || c == ' ');
    let (stem, extension) = split(plain);
    let first = stem.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let device = matches!(&*first, "CON" | "PRN" | "AUX" | "NUL") || first.len() == 4 && matches!(&first[..3], "COM" | "LPT") && first.ends_with(|c: char| c.is_ascii_digit());
    let mut end = stem.len().min(200 - extension.len());
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{}{extension}", if device { "_" } else { "" }, stem[..end].trim_end())
}

/// The name taken from the address.
pub(crate) fn name_in(url: &Url) -> String {
    let path = if url.is_http() || url.scheme == "file" { url.path.split(['?', '#']).next().unwrap_or_default() } else { "" };
    let last = path.rsplit('/').next().unwrap_or_default();
    let name = clean(&String::from_utf8_lossy(&percent_decode(last)));
    if name.is_empty() { "download".into() } else { name }
}

fn with_extension(name: String, kind: &str) -> String {
    if !split(&name).1.is_empty() {
        return name;
    }
    let kind = essence(kind);
    KINDS.iter().find(|k| k.1 == kind).map_or(name.clone(), |k| format!("{name}.{}", k.0))
}

/// File extensions and types. A file without an extension gets the first one of its type.
const KINDS: &[(&str, &str)] = &[
    ("pdf", "application/pdf"), ("zip", "application/zip"), ("json", "application/json"), ("xml", "text/xml"), ("gz", "application/gzip"),
    ("html", "text/html"), ("htm", "text/html"), ("txt", "text/plain"), ("csv", "text/csv"), ("css", "text/css"), ("js", "text/javascript"), ("md", "text/markdown"),
    ("png", "image/png"), ("jpg", "image/jpeg"), ("jpeg", "image/jpeg"), ("gif", "image/gif"), ("webp", "image/webp"), ("avif", "image/avif"), ("svg", "image/svg+xml"),
    ("bmp", "image/bmp"), ("ico", "image/x-icon"), ("tif", "image/tiff"), ("tiff", "image/tiff"), ("heic", "image/heic"),
    ("mp3", "audio/mpeg"), ("ogg", "audio/ogg"), ("wav", "audio/wav"), ("flac", "audio/flac"), ("m4a", "audio/mp4"),
    ("mp4", "video/mp4"), ("webm", "video/webm"), ("mkv", "video/x-matroska"), ("mov", "video/quicktime"), ("avi", "video/x-msvideo"),
    ("doc", "application/msword"), ("docx", "application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
    ("xls", "application/vnd.ms-excel"), ("xlsx", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
    ("ppt", "application/vnd.ms-powerpoint"), ("pptx", "application/vnd.openxmlformats-officedocument.presentationml.presentation"),
    ("odt", "application/vnd.oasis.opendocument.text"), ("ods", "application/vnd.oasis.opendocument.spreadsheet"), ("rtf", "application/rtf"), ("epub", "application/epub+zip"),
];

/// Type of a file by its extension; empty when unknown.
pub(crate) fn kind_of(name: &str) -> &'static str {
    let own = name.rsplit_once('.').map(|n| n.1.to_ascii_lowercase()).unwrap_or_default();
    KINDS.iter().find(|k| k.0 == own).map_or("", |k| k.1)
}

/// The type without parameters, in lower case.
fn essence(kind: &str) -> String {
    kind.split(';').next().unwrap_or_default().trim().to_ascii_lowercase()
}

/// Whether the server wants the response saved rather than shown.
pub(crate) fn is_attachment(headers: &Headers) -> bool {
    find(headers, "content-disposition").is_some_and(|d| essence(d) == "attachment")
}

/// Whether this is a page that may refer to other files.
pub(crate) fn is_html(headers: &Headers) -> bool {
    matches!(&*essence(find(headers, "content-type").unwrap_or("text/html")), "text/html" | "application/xhtml+xml")
}

/// Whether this type means a PDF file.
pub(crate) fn is_pdf(kind: &str) -> bool {
    matches!(&*essence(kind), "application/pdf" | "application/x-pdf")
}

/// Whether we can show content of this type in a tab.
pub(crate) fn is_shown(headers: &Headers) -> bool {
    let kind = essence(find(headers, "content-type").unwrap_or_default());
    match kind.split_once('/') {
        Some(("image", k)) => matches!(k, "png" | "x-png" | "apng" | "jpeg" | "jpg" | "pjpeg" | "gif" | "webp" | "bmp" | "x-ms-bmp" | "svg+xml" | "x-icon" | "vnd.microsoft.icon"),
        Some(("text", _)) | None => true,
        Some(_) if is_pdf(&kind) => true,
        Some((_, k)) => ["html", "xml", "json", "javascript", "ecmascript"].iter().any(|t| k.contains(t)) && !k.contains("officedocument"),
    }
}

/// The name from `Content-Disposition` as in RFC 6266. `filename*` matters more.
fn told_name(header: &str) -> Option<String> {
    let mut rest = header.split_once(';')?.1;
    let (mut plain, mut coded) = (None, None);
    while !rest.trim().is_empty() {
        let (name, after) = rest.split_once('=')?;
        let name = name.trim_matches(|c: char| c == ';' || c.is_whitespace()).to_ascii_lowercase();
        let after = after.trim_start();
        let mut value = String::new();
        if let Some(quoted) = after.strip_prefix('"') {
            let mut chars = quoted.char_indices();
            rest = "";
            while let Some((i, c)) = chars.next() {
                match c {
                    '"' => {
                        rest = &quoted[i + 1..];
                        break;
                    }
                    // A backslash before an ordinary character is most likely a Windows path, not an escape.
                    '\\' if quoted[i + 1..].starts_with(['"', '\\']) => value.extend(chars.next().map(|c| c.1)),
                    c => value.push(c),
                }
            }
        } else {
            let (v, r) = after.split_once(';').unwrap_or((after, ""));
            (value, rest) = (v.trim().to_owned(), r);
        }
        match &*name {
            "filename" => plain = plain.or(Some(value)),
            "filename*" => coded = coded.or_else(|| extended(&value)),
            _ => {}
        }
    }
    // Some servers encode the plain name like an address. Chrome decodes it.
    coded.or_else(|| plain.map(|p| String::from_utf8(percent_decode(&p)).unwrap_or(p)))
}

/// The `UTF-8'pl'%C5%BC.txt` form from RFC 8187.
fn extended(value: &str) -> Option<String> {
    let mut parts = value.splitn(3, '\'');
    let (charset, _, text) = (parts.next()?, parts.next()?, parts.next()?);
    let coding = encoding_rs::Encoding::for_label(charset.as_bytes())?;
    Some(coding.decode(&percent_decode(text)).0.into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_names() {
        for (from, to) in [
            ("raport.pdf", "raport.pdf"),
            ("../../.bashrc", "bashrc"),
            ("C:\\Users\\x\\plik.txt", "plik.txt"),
            ("/etc/passwd", "passwd"),
            ("..", ""),
            ("a\0b\r\nc.txt", "abc.txt"),
            ("zdj\u{202E}gpj.exe", "zdjgpj.exe"),
            ("a<b>:\"|?*.txt", "a_b______.txt"),
            ("  dużo   spacji . ", "dużo spacji"),
            ("CON.txt", "_CON.txt"),
            ("com1", "_com1"),
            ("nul.tar.gz", "_nul.tar.gz"),
            ("katalog/", "katalog"),
        ] {
            assert_eq!(clean(from), to, "{from:?}");
        }
        let long = clean(&format!("{}.pdf", "ż".repeat(300)));
        assert!(long.len() <= 200 && long.ends_with("ż.pdf"));
        assert!(clean(&"ż".repeat(300)).len() <= 200);
    }

    #[test]
    fn name_from_header() {
        for (header, name) in [
            ("attachment; filename=\"a b.txt\"", Some("a b.txt")),
            ("attachment; filename=a.txt; size=3", Some("a.txt")),
            ("attachment; filename=\"zly.txt\"; filename*=UTF-8''za%C5%BC%C3%B3%C5%82%C4%87.txt", Some("zażółć.txt")),
            ("attachment; filename*=iso-8859-2''%BF.txt; filename=x", Some("ż.txt")),
            ("attachment; filename=\"a\\\"b;c.txt\"", Some("a\"b;c.txt")),
            ("attachment; filename=\"C:\\dir\\x.txt\"", Some("C:\\dir\\x.txt")),
            ("attachment; filename=%C5%BC.txt", Some("ż.txt")),
            ("attachment; filename=100%.txt", Some("100%.txt")),
            ("attachment", None),
            ("attachment; filename", None),
            ("attachment; filename=\"bez końca", Some("bez końca")),
        ] {
            assert_eq!(told_name(header).as_deref(), name, "{header}");
        }
        let url = |s: &str| Url::parse(s).unwrap();
        assert_eq!(name_in(&url("https://a.pl/x/raport%20roczny.pdf?v=1/2")), "raport roczny.pdf");
        assert_eq!(name_in(&url("https://a.pl/x/..%2F..%2Fetc")), "etc");
        assert_eq!(name_in(&url("https://a.pl/")), "download");
        assert_eq!(with_extension("plik".into(), "application/pdf; x=1"), "plik.pdf");
        assert_eq!(with_extension("plik.bin".into(), "application/pdf"), "plik.bin");
    }

    #[test]
    fn what_can_be_shown() {
        let shown = |k: &str| is_shown(&[("Content-Type".into(), k.into())]);
        for k in ["", "text/html; charset=utf-8", "text/x-cokolwiek", "application/xhtml+xml", "application/json", "application/pdf", "image/PNG", "image/svg+xml"] {
            assert!(shown(k), "{k}");
        }
        for k in ["application/octet-stream", "application/zip", "video/mp4", "image/tiff", "application/vnd.openxmlformats-officedocument.wordprocessingml.document"] {
            assert!(!shown(k), "{k}");
        }
        assert!(is_attachment(&[("content-disposition".into(), "Attachment;filename=x".into())]));
        assert!(!is_attachment(&[("content-disposition".into(), "inline; filename=attachment".into())]));
    }

    #[test]
    fn existing_files_stay() {
        let dir = std::env::temp_dir().join(format!("rustafari-pobrane-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let save = |name: &str, data: &str| {
            let d = Download::new(Url::parse("blob:x").unwrap(), Some(name), &dir, Arc::default());
            d.store("text/plain", data.as_bytes());
            assert_eq!(d.state(), State::Done);
            d.name()
        };
        assert_eq!([save("a.tar.gz", "1"), save("a.tar.gz", "2"), save("../a", "3")], ["a.tar.gz", "a (1).tar.gz", "a.txt"]);
        assert_eq!(std::fs::read_to_string(dir.join("a.tar.gz")).unwrap(), "1");
        // A cancelled download leaves nothing behind.
        let d = Download::new(Url::parse("blob:x").unwrap(), Some("b"), &dir, Arc::default());
        d.begin(&d.url, &[]).write_all(b"x").unwrap();
        assert!(dir.join("b.part").exists());
        d.cancel();
        d.finish(Err("przerwane".into()));
        assert_eq!((d.state(), std::fs::read_dir(&dir).unwrap().count()), (State::Cancelled, 3));
        std::fs::remove_dir_all(&dir).unwrap();
        // A folder that cannot be created gives a clear error.
        std::fs::write(&dir, "").unwrap();
        let d = Download::new(Url::parse("blob:x").unwrap(), Some("b"), &dir, Arc::default());
        d.store("", b"");
        assert!(matches!(d.state(), State::Failed(_)));
        std::fs::remove_file(&dir).unwrap();
    }
}
