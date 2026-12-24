//! Zapis plików z sieci do katalogu pobrań.
//!
//! Treść idzie porcjami prosto na dysk, do pliku z końcówką `.part`, który dostaje właściwą nazwę dopiero na końcu.
//! Gotowego pliku przeglądarka nie otwiera ani nie uruchamia.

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
    /// Nazwa, o którą prosi strona albo serwer, już oczyszczona.
    name: String,
    dir: PathBuf,
    part: Option<PathBuf>,
    /// Gotowy plik.
    path: Option<PathBuf>,
    total: Option<u64>,
    state: State,
}

/// Jedno pobranie. Wątek sieci je prowadzi, a okno tylko na nie patrzy i może je przerwać.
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
    /// `name` to nazwa z atrybutu `download`. Serwer może podać inną.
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

    /// Nazwa do pokazania.
    pub fn name(&self) -> String {
        let i = self.inner.lock().unwrap();
        let own = i.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
        own.unwrap_or_else(|| if i.name.is_empty() { name_in(&self.url) } else { i.name.clone() })
    }

    pub fn path(&self) -> Option<PathBuf> {
        self.inner.lock().unwrap().path.clone()
    }

    /// Ile bajtów już jest i ile ma być razem, jeśli serwer to podał.
    pub fn progress(&self) -> (u64, Option<u64>) {
        (self.got.load(Ordering::Relaxed), self.inner.lock().unwrap().total)
    }

    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// Zakłada plik tymczasowy, gdy znane są nagłówki. Błąd wróci przy pierwszym zapisie.
    pub(crate) fn begin(self: &Arc<Self>, url: &Url, headers: &Headers) -> Box<dyn Write> {
        let mut i = self.inner.lock().unwrap();
        let told = find(headers, "content-disposition").and_then(told_name).map(|n| clean(&n)).filter(|n| !n.is_empty());
        let name = told.unwrap_or_else(|| if i.name.is_empty() { name_in(url) } else { std::mem::take(&mut i.name) });
        i.name = with_extension(name, find(headers, "content-type").unwrap_or_default());
        // Długość dotyczy treści przed rozpakowaniem.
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

    /// Kończy pobranie: nadaje plikowi nazwę albo po nim sprząta.
    pub(crate) fn finish(&self, result: Result<(), String>) {
        let mut i = self.inner.lock().unwrap();
        let part = i.part.take();
        let done = result.and_then(|_| {
            let part = part.as_ref().ok_or("nie ma czego zapisać")?;
            // Pusty plik zajmuje wolną nazwę, żeby nikt inny jej nie wziął, zanim zastąpi go właściwy.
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
                    // Błąd dysku mówi więcej niż przerwane przez niego połączenie.
                    State::Failed(own) => State::Failed(own.clone()),
                    _ => State::Failed(e),
                }
            }
        };
    }

    /// Zapisuje treść, którą strona ma już u siebie.
    pub(crate) fn store(self: &Arc<Self>, kind: &str, data: &[u8]) {
        let mut out = self.begin(&self.url, &[("content-type".into(), kind.into()), ("content-length".into(), data.len().to_string())]);
        let done = out.write_all(data).map_err(|e| e.to_string());
        drop(out);
        self.finish(done);
    }
}

/// Plik, który liczy zapisane bajty.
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
            // Pusta odpowiedź nic nie zapisuje, więc błąd wychodzi dopiero tutaj.
            Err(_) => self.write(&[]).map(drop),
        }
    }
}

/// Tworzy plik o pierwszej wolnej nazwie: `a.txt`, `a (1).txt` i tak dalej. Istniejącego nigdy nie rusza.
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

/// Dzieli nazwę na początek i rozszerzenie z kropką. `.tar.gz` to jedno rozszerzenie.
fn split(name: &str) -> (&str, &str) {
    let Some(mut i) = name.rfind('.').filter(|&i| i > 0 && name.len() - i <= 16) else { return (name, "") };
    if name[..i].ends_with(".tar") && i > 4 {
        i -= 4;
    }
    name.split_at(i)
}

/// Bezpieczna nazwa pliku: bez ścieżki, znaków sterujących i tych, których nie przyjmie Windows. Może wyjść pusta.
fn clean(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).find(|p| !p.trim().is_empty()).unwrap_or_default();
    // Znaki zmieniające kierunek pisma i niewidoczne mogą ukryć prawdziwe rozszerzenie.
    let hidden = |c: char| c.is_control() || matches!(c, '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FEFF}' | '\u{FFFD}');
    let plain: String = last.chars().filter(|&c| !hidden(c)).map(|c| if "<>:\"|?*".contains(c) { '_' } else { c }).collect();
    let plain = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    // Kropka na początku ukryłaby plik, a na końcu przeszkadza na Windows.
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

/// Nazwa z adresu.
fn name_in(url: &Url) -> String {
    let path = if url.is_http() || url.scheme == "file" { url.path.split(['?', '#']).next().unwrap_or_default() } else { "" };
    let last = path.rsplit('/').next().unwrap_or_default();
    let name = clean(&String::from_utf8_lossy(&percent_decode(last)));
    if name.is_empty() { "pobrany plik".into() } else { name }
}

fn with_extension(name: String, kind: &str) -> String {
    if !split(&name).1.is_empty() {
        return name;
    }
    let kind = essence(kind);
    KINDS.iter().find(|k| k.1 == kind).map_or(name.clone(), |k| format!("{name}.{}", k.0))
}

/// Rozszerzenia i typy plików. Pierwsze rozszerzenie danego typu dostaje plik bez własnego.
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

/// Typ pliku według rozszerzenia nazwy, a nieznany pusty.
pub(crate) fn kind_of(name: &str) -> &'static str {
    let own = name.rsplit_once('.').map(|n| n.1.to_ascii_lowercase()).unwrap_or_default();
    KINDS.iter().find(|k| k.0 == own).map_or("", |k| k.1)
}

/// Typ bez parametrów, małymi literami.
fn essence(kind: &str) -> String {
    kind.split(';').next().unwrap_or_default().trim().to_ascii_lowercase()
}

/// Czy serwer każe zapisać odpowiedź zamiast ją pokazać.
pub(crate) fn is_attachment(headers: &Headers) -> bool {
    find(headers, "content-disposition").is_some_and(|d| essence(d) == "attachment")
}

/// Czy potrafimy pokazać treść tego typu w karcie.
pub(crate) fn is_shown(headers: &Headers) -> bool {
    let kind = essence(find(headers, "content-type").unwrap_or_default());
    match kind.split_once('/') {
        Some(("image", k)) => matches!(k, "png" | "x-png" | "apng" | "jpeg" | "jpg" | "pjpeg" | "gif" | "webp" | "bmp" | "x-ms-bmp" | "svg+xml" | "x-icon" | "vnd.microsoft.icon"),
        Some(("text", _)) | None => true,
        Some((_, k)) => ["html", "xml", "json", "javascript", "ecmascript"].iter().any(|t| k.contains(t)) && !k.contains("officedocument"),
    }
}

/// Nazwa z nagłówka `Content-Disposition` według RFC 6266. `filename*` jest ważniejsze.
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
                    // Ukośnik przed zwykłym znakiem to najpewniej ścieżka z Windows, a nie zapis specjalny.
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
    // Część serwerów koduje zwykłą nazwę jak adres. Chrome ją rozkodowuje.
    coded.or_else(|| plain.map(|p| String::from_utf8(percent_decode(&p)).unwrap_or(p)))
}

/// Zapis `UTF-8'pl'%C5%BC.txt` z RFC 8187.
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
    fn bezpieczne_nazwy() {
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
    fn nazwa_z_naglowka() {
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
        assert_eq!(name_in(&url("https://a.pl/")), "pobrany plik");
        assert_eq!(with_extension("plik".into(), "application/pdf; x=1"), "plik.pdf");
        assert_eq!(with_extension("plik.bin".into(), "application/pdf"), "plik.bin");
    }

    #[test]
    fn co_da_sie_pokazac() {
        let shown = |k: &str| is_shown(&[("Content-Type".into(), k.into())]);
        for k in ["", "text/html; charset=utf-8", "text/x-cokolwiek", "application/xhtml+xml", "application/json", "image/PNG", "image/svg+xml"] {
            assert!(shown(k), "{k}");
        }
        for k in ["application/octet-stream", "application/pdf", "application/zip", "video/mp4", "image/tiff", "application/vnd.openxmlformats-officedocument.wordprocessingml.document"] {
            assert!(!shown(k), "{k}");
        }
        assert!(is_attachment(&[("content-disposition".into(), "Attachment;filename=x".into())]));
        assert!(!is_attachment(&[("content-disposition".into(), "inline; filename=attachment".into())]));
    }

    #[test]
    fn istniejace_pliki_zostaja() {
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
        // Przerwane pobranie nic po sobie nie zostawia.
        let d = Download::new(Url::parse("blob:x").unwrap(), Some("b"), &dir, Arc::default());
        d.begin(&d.url, &[]).write_all(b"x").unwrap();
        assert!(dir.join("b.part").exists());
        d.cancel();
        d.finish(Err("przerwane".into()));
        assert_eq!((d.state(), std::fs::read_dir(&dir).unwrap().count()), (State::Cancelled, 3));
        std::fs::remove_dir_all(&dir).unwrap();
        // Katalog, którego nie da się utworzyć, daje zrozumiały błąd.
        std::fs::write(&dir, "").unwrap();
        let d = Download::new(Url::parse("blob:x").unwrap(), Some("b"), &dir, Arc::default());
        d.store("", b"");
        assert!(matches!(d.state(), State::Failed(_)));
        std::fs::remove_file(&dir).unwrap();
    }
}
