//! Wysyłanie formularzy: zbieranie pól i kodowanie treści według specyfikacji HTML.

use crate::download::kind_of;
use rf_dom::{Control, Document, NodeId, Picked};
use rf_net::{Part, Request, Url};
use std::{
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
    time::UNIX_EPOCH,
};

/// Opis pliku wybranego przez użytkownika. Katalogów i rzeczy, które nie są zwykłymi plikami, nie da się wysłać.
pub fn picked(path: &Path) -> Option<Picked> {
    static LAST: AtomicU64 = AtomicU64::new(1);
    let m = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
    let name = path.file_name()?.to_string_lossy().into_owned();
    let modified = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |t| t.as_millis() as u64);
    Some(Picked { id: LAST.fetch_add(1, Ordering::Relaxed), path: path.to_owned(), kind: kind_of(&name), name, size: m.len(), modified })
}

/// Czy plik o tej nazwie pasuje do atrybutu `accept`. Pusty przyjmuje wszystko.
pub fn accepts(accept: &str, name: &str) -> bool {
    let (name, kind) = (name.to_lowercase(), kind_of(name));
    let mut list = accept.split(',').map(|a| a.trim().to_lowercase()).filter(|a| !a.is_empty()).peekable();
    list.peek().is_none()
        || list.any(|a| match a.strip_suffix("/*") {
            _ if a.starts_with('.') => name.ends_with(&a),
            Some("*") => true,
            Some(group) => kind.split('/').next() == Some(group),
            None => a == kind,
        })
}

/// Wartość pola: tekst albo plik. Puste pole pliku wysyła plik bez nazwy.
enum Value<'a> {
    Text(String),
    File(Option<&'a Picked>),
}

impl Value<'_> {
    /// Poza `multipart/form-data` plik to tylko jego nazwa.
    fn text(&self) -> &str {
        match self {
            Value::Text(s) => s,
            Value::File(f) => f.map_or("", |f| &f.name),
        }
    }
}

/// Kodowanie `application/x-www-form-urlencoded`.
pub fn urlencode(s: &str, out: &mut String) {
    for b in s.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => out.push(b as char),
            b' ' => out.push('+'),
            _ => *out += &format!("%{b:02X}"),
        }
    }
}

/// Pary nazwa i wartość w kolejności pól. `button` to przycisk, którym wysłano formularz, a `at` miejsce kliknięcia w obraz.
fn entries(doc: &Document, form: NodeId, button: Option<NodeId>, at: (f32, f32)) -> Vec<(String, Value<'_>)> {
    let mut out = Vec::new();
    for n in doc.controls(Some(form)) {
        let kind = doc.control(n).unwrap();
        let name = doc.attr(n, "name").unwrap_or_default();
        let skipped = match kind {
            Control::Submit | Control::Image => button != Some(n),
            Control::Reset | Control::Button => true,
            Control::Check | Control::Radio => !doc.is_checked(n),
            _ => false,
        };
        if skipped || doc.is_disabled(n) || doc.ancestors(n).any(|p| doc.is_html(p, "datalist")) {
            continue;
        }
        if kind == Control::Image {
            let prefix = if name.is_empty() { String::new() } else { format!("{name}.") };
            out.extend([("x", at.0), ("y", at.1)].map(|(k, v)| (format!("{prefix}{k}"), Value::Text((v.max(0.0) as i32).to_string()))));
            continue;
        }
        if name.is_empty() {
            continue;
        }
        let mut add = |v: &str| out.push((lines(name), Value::Text(lines(v))));
        match kind {
            Control::Select if doc.attr(n, "multiple").is_some() => {
                doc.options(n).filter(|&o| doc.is_checked(o) && !doc.is_disabled(o)).for_each(|o| add(&doc.value(o)));
            }
            Control::Select => doc.selected(n).filter(|&o| !doc.is_disabled(o)).into_iter().for_each(|o| add(&doc.value(o))),
            Control::Hidden if name.eq_ignore_ascii_case("_charset_") => add("UTF-8"),
            Control::File => match doc.files(n) {
                [] => out.push((lines(name), Value::File(None))),
                files => out.extend(files.iter().map(|f| (lines(name), Value::File(Some(f))))),
            },
            Control::Range => add(&doc.range(n).value.to_string()),
            _ => add(&doc.value(n)),
        }
    }
    out
}

/// Końce wierszy w wysyłanych danych to zawsze CRLF.
fn lines(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n").replace('\n', "\r\n")
}

/// Pierwszy przycisk wysyłający. Naciska go Enter w polu tekstowym.
pub fn default_button(doc: &Document, form: NodeId) -> Option<NodeId> {
    doc.controls(Some(form)).find(|&n| matches!(doc.control(n), Some(Control::Submit | Control::Image)))
}

/// Pierwsze wymagane pole, które zostało puste.
pub fn missing(doc: &Document, form: NodeId) -> Option<NodeId> {
    doc.controls(Some(form)).find(|&n| doc.is_missing(n))
}

/// Żądanie, które wysyła formularz. `None`, gdy adres nie jest stroną z sieci: formularz nie może
/// czytać plików z dysku ani uruchamiać `javascript:`.
pub fn request(doc: &Document, form: NodeId, button: Option<NodeId>, at: (f32, f32), page: &Url, base: &Url) -> Option<Request> {
    // Przycisk może zmienić cel i sposób wysłania formularza.
    let setting = |own: &str, name: &str| button.and_then(|b| doc.attr(b, own)).or_else(|| doc.attr(form, name)).unwrap_or_default().trim();
    let action = setting("formaction", "action");
    let url = if action.is_empty() { page.clone() } else { base.join(action)? };
    let url = Some(Url { fragment: None, ..url }).filter(Url::is_http)?;
    let method = setting("formmethod", "method");
    if method.eq_ignore_ascii_case("dialog") {
        return None;
    }
    let list = entries(doc, form, button, at);
    let mut coded = String::new();
    for (k, v) in &list {
        if !coded.is_empty() {
            coded.push('&');
        }
        urlencode(k, &mut coded);
        coded.push('=');
        urlencode(v.text(), &mut coded);
    }
    if !method.eq_ignore_ascii_case("post") {
        let path = url.path.split('?').next().unwrap_or("/");
        return Some(Url { path: format!("{path}?{coded}"), ..url }.into());
    }
    let (kind, data): (String, Vec<Part>) = match setting("formenctype", "enctype").to_ascii_lowercase().as_str() {
        "multipart/form-data" => multipart(&list),
        "text/plain" => ("text/plain; charset=UTF-8".into(), vec![bytes(list.iter().map(|(k, v)| format!("{k}={}\r\n", v.text())).collect())]),
        _ => ("application/x-www-form-urlencoded".into(), vec![bytes(coded)]),
    };
    Some(Request::post(url, &kind, data))
}

fn bytes(s: String) -> Part {
    Part::Bytes(s.into_bytes().into())
}

/// Pliki idą prosto z dysku, w miarę wysyłania.
fn multipart(list: &[(String, Value)]) -> (String, Vec<Part>) {
    // Losowa granica nie wystąpi w danych, nawet w pliku, którego nie czytamy z góry.
    let mut random = [0; 16];
    rf_net::random(&mut random);
    let mark = format!("----RustafariFormBoundary{:032x}", u128::from_le_bytes(random));
    let quote = |s: &str| s.replace("\r\n", "\n").replace(['\r', '\n'], "%0D%0A").replace('"', "%22");
    let (mut out, mut text) = (Vec::new(), String::new());
    for (k, v) in list {
        text += &format!("--{mark}\r\nContent-Disposition: form-data; name=\"{}\"", quote(k));
        match v {
            Value::Text(v) => text += &format!("\r\n\r\n{v}"),
            Value::File(f) => {
                let kind = f.map(|f| f.kind).filter(|k| !k.is_empty()).unwrap_or("application/octet-stream");
                text += &format!("; filename=\"{}\"\r\nContent-Type: {kind}\r\n\r\n", quote(v.text()));
                if let Some(f) = f {
                    out.push(bytes(std::mem::take(&mut text)));
                    out.push(Part::File(f.path.clone(), f.size));
                }
            }
        }
        text += "\r\n";
    }
    out.push(bytes(format!("{text}--{mark}--\r\n")));
    (format!("multipart/form-data; boundary={mark}"), out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn send(html: &str, button: Option<&str>) -> Option<Request> {
        let doc = rf_html::parse(html);
        let find = |f: &dyn Fn(NodeId) -> bool| doc.descendants(NodeId::ROOT).find(|&n| f(n));
        let form = find(&|n| doc.is_html(n, "form")).unwrap();
        let button = button.map(|id| find(&|n| doc.attr(n, "id") == Some(id)).unwrap());
        let page = Url::parse("https://a.pl/b/c?stare=1#x").unwrap();
        request(&doc, form, button, (3.7, 5.0), &page, &page)
    }

    const FIELDS: &str = "<input name=q value='zażółć +&='><input value=beznazwy><input name=c type=checkbox><input name=d type=checkbox checked>
        <input type=radio name=r value=1><input type=radio name=r value=2 checked><input name=off value=x disabled>
        <select name=s><option>jeden<option value=2 selected>dwa</select><select name=m multiple><option selected>a<option>b<option selected>c</select>
        <textarea name=t>\nx\ny</textarea><button name=b1 value=1 id=b1></button><input type=submit name=b2 value=2 id=b2><input type=image name=i id=i>";

    #[test]
    fn get() {
        let r = send(&format!("<form action='/szukaj?a=1'>{FIELDS}</form><input name=obce>"), Some("b2")).unwrap();
        assert_eq!(r.method, "GET");
        assert_eq!(r.url.to_string(), "https://a.pl/szukaj?q=za%C5%BC%C3%B3%C5%82%C4%87+%2B%26%3D&d=on&r=2&s=2&m=a&m=c&t=x%0D%0Ay&b2=2");
        assert_eq!(send("<form><input type=image name=i id=i>", Some("i")).unwrap().url.to_string(), "https://a.pl/b/c?i.x=3&i.y=5");
        assert_eq!(send("<form id=f></form><input form=f name=z value=1>", None).unwrap().url.path, "/b/c?z=1");
    }

    #[test]
    fn post() {
        let body = |html: &str| send(html, None).map(|r| (r.headers[0].1.clone(), std::io::read_to_string(r.body.read()).unwrap())).unwrap();
        let (kind, data) = body("<form method=POST><input name=a value='1 2'><input name=b value=ż>");
        assert_eq!((kind.as_str(), data.as_str()), ("application/x-www-form-urlencoded", "a=1+2&b=%C5%BC"));
        let (kind, data) = body("<form method=post enctype=multipart/form-data><input name='a\"' value=x><input type=file name=p>");
        let mark = kind.strip_prefix("multipart/form-data; boundary=").unwrap();
        assert_eq!(data, format!("--{mark}\r\nContent-Disposition: form-data; name=\"a%22\"\r\n\r\nx\r\n--{mark}\r\nContent-Disposition: form-data; name=\"p\"; filename=\"\"\r\nContent-Type: application/octet-stream\r\n\r\n\r\n--{mark}--\r\n"));
    }

    #[test]
    fn typy_plikow() {
        assert!(accepts("", "x") && accepts("image/*", "a.PNG") && accepts(".PDF, text/plain", "a.b.pdf") && accepts("text/plain", "a.txt") && accepts("*/*", "x"));
        assert!(!accepts("image/*", "a.pdf") && !accepts("image/*", "png") && !accepts(".pdf", "pdf"));
    }

    #[test]
    fn niedozwolone_cele() {
        for action in ["file:///etc/passwd", "javascript:alert(1)", "data:text/html,x", "mailto:a@b.c"] {
            assert!(send(&format!("<form action='{action}'><input name=a>"), None).is_none(), "{action}");
        }
        assert!(send("<form method=dialog>", None).is_none());
        assert_eq!(send("<form action=x><button id=b formaction='/inny' formmethod=post>", Some("b")).unwrap().url.path, "/inny");
    }

    #[test]
    fn wymagane_pola() {
        let doc = rf_html::parse("<form><input required value=a><input id=x type=radio name=r required><input type=radio name=r>");
        let form = doc.descendants(NodeId::ROOT).find(|&n| doc.is_html(n, "form")).unwrap();
        assert_eq!(missing(&doc, form).and_then(|n| doc.attr(n, "id")), Some("x"));
    }
}
