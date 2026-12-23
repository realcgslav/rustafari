//! Wysyłanie formularzy: zbieranie pól i kodowanie treści według specyfikacji HTML.

use crate::loader::{Body, Request};
use rf_dom::{Control, Document, NodeId};
use rf_net::Url;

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
fn entries(doc: &Document, form: NodeId, button: Option<NodeId>, at: (f32, f32)) -> Vec<(String, String)> {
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
            out.extend([("x", at.0), ("y", at.1)].map(|(k, v)| (format!("{prefix}{k}"), (v.max(0.0) as i32).to_string())));
            continue;
        }
        if name.is_empty() {
            continue;
        }
        let mut add = |v: &str| out.push((lines(name), lines(v)));
        match kind {
            Control::Select if doc.attr(n, "multiple").is_some() => {
                doc.options(n).filter(|&o| doc.is_checked(o) && !doc.is_disabled(o)).for_each(|o| add(&doc.value(o)));
            }
            Control::Select => doc.selected(n).filter(|&o| !doc.is_disabled(o)).into_iter().for_each(|o| add(&doc.value(o))),
            Control::Hidden if name.eq_ignore_ascii_case("_charset_") => add("UTF-8"),
            // Wysyłanie plików jeszcze nie działa, a puste pole pliku wysyła pustą nazwę.
            Control::File => add(""),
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
    doc.controls(Some(form)).filter(|&n| doc.attr(n, "required").is_some() && !doc.is_disabled(n)).find(|&n| match doc.control(n) {
        Some(Control::Check) => !doc.is_checked(n),
        Some(Control::Radio) => !doc.radio_group(n).iter().any(|&r| doc.is_checked(r)),
        Some(Control::Select) => doc.selected(n).is_none_or(|o| doc.value(o).is_empty()),
        Some(Control::Text | Control::Password | Control::TextArea) => doc.attr(n, "readonly").is_none() && doc.value(n).is_empty(),
        _ => false,
    })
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
        urlencode(v, &mut coded);
    }
    if !method.eq_ignore_ascii_case("post") {
        let path = url.path.split('?').next().unwrap_or("/");
        return Some(Request { url: Url { path: format!("{path}?{coded}"), ..url }, body: None });
    }
    let body = match setting("formenctype", "enctype").to_ascii_lowercase().as_str() {
        "multipart/form-data" => multipart(doc, form, &list),
        "text/plain" => Body { kind: "text/plain; charset=UTF-8".into(), data: list.iter().map(|(k, v)| format!("{k}={v}\r\n")).collect::<String>().into() },
        _ => Body { kind: "application/x-www-form-urlencoded".into(), data: coded.into() },
    };
    Some(Request { url, body: Some(body) })
}

fn multipart(doc: &Document, form: NodeId, list: &[(String, String)]) -> Body {
    // Granica nie może wystąpić w danych, więc wydłużamy ją, dopóki się w nich pojawia.
    let mut mark = String::from("----FormBoundary");
    while list.iter().any(|(k, v)| k.contains(&mark) || v.contains(&mark)) {
        mark.push('x');
    }
    let quote = |s: &str| s.replace("\r\n", "%0D%0A").replace('"', "%22");
    let file = |name: &str| doc.controls(Some(form)).any(|n| doc.control(n) == Some(Control::File) && doc.attr(n, "name") == Some(name));
    let mut out = String::new();
    for (k, v) in list {
        let extra = if file(k) { "; filename=\"\"\r\nContent-Type: application/octet-stream" } else { "" };
        out += &format!("--{mark}\r\nContent-Disposition: form-data; name=\"{}\"{extra}\r\n\r\n{v}\r\n", quote(k));
    }
    Body { kind: format!("multipart/form-data; boundary={mark}"), data: format!("{out}--{mark}--\r\n").into() }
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
        assert!(r.body.is_none());
        assert_eq!(r.url.to_string(), "https://a.pl/szukaj?q=za%C5%BC%C3%B3%C5%82%C4%87+%2B%26%3D&d=on&r=2&s=2&m=a&m=c&t=x%0D%0Ay&b2=2");
        assert_eq!(send("<form><input type=image name=i id=i>", Some("i")).unwrap().url.to_string(), "https://a.pl/b/c?i.x=3&i.y=5");
        assert_eq!(send("<form id=f></form><input form=f name=z value=1>", None).unwrap().url.path, "/b/c?z=1");
    }

    #[test]
    fn post() {
        let body = |html: &str| send(html, None).unwrap().body.map(|b| (b.kind, String::from_utf8(b.data).unwrap())).unwrap();
        let (kind, data) = body("<form method=POST><input name=a value='1 2'><input name=b value=ż>");
        assert_eq!((kind.as_str(), data.as_str()), ("application/x-www-form-urlencoded", "a=1+2&b=%C5%BC"));
        let (kind, data) = body("<form method=post enctype=multipart/form-data><input name='a\"' value=----FormBoundary><input type=file name=p>");
        assert_eq!(kind, "multipart/form-data; boundary=----FormBoundaryx");
        assert!(data.starts_with("------FormBoundaryx\r\nContent-Disposition: form-data; name=\"a%22\"\r\n\r\n----FormBoundary\r\n"), "{data}");
        assert!(data.contains("name=\"p\"; filename=\"\"\r\nContent-Type: application/octet-stream\r\n\r\n\r\n") && data.ends_with("--\r\n"), "{data}");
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
