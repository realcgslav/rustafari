//! Zapis drzewa jako HTML i XML.

use crate::world::{R, arg_node, world};
use rf_dom::{Document, NodeData, NodeId, Ns};
use rf_js::{Args, Vm};

const VOID: &[&str] = &["area", "base", "basefont", "bgsound", "br", "col", "embed", "frame", "hr", "img", "input", "keygen", "link", "meta", "param", "source", "track", "wbr"];
const RAW: &[&str] = &["style", "script", "xmp", "iframe", "noembed", "noframes", "plaintext", "noscript"];

fn escape(out: &mut String, s: &str, attr: bool) {
    let mut from = 0;
    for (i, c) in s.char_indices() {
        let e = match c {
            '&' => "&amp;",
            '<' => "&lt;",
            '>' => "&gt;",
            '"' if attr => "&quot;",
            '\u{A0}' => "&nbsp;",
            _ => continue,
        };
        out.push_str(&s[from..i]);
        out.push_str(e);
        from = i + c.len_utf8();
    }
    out.push_str(&s[from..]);
}

fn open(d: &Document, n: NodeId, out: &mut String) {
    out.push('<');
    out.push_str(d.tag(n).unwrap_or_default());
    for (k, v) in d.attrs(n) {
        out.push(' ');
        out.push_str(d.names.str(k));
        out.push_str("=\"");
        escape(out, v, true);
        out.push('"');
    }
    out.push('>');
}

/// Pierwsze dziecko do zapisania: dla szablonu jego treść.
fn inner(d: &Document, n: NodeId) -> Option<NodeId> {
    d.first_child(d.contents(n).unwrap_or(n))
}

fn leaf(d: &Document, n: NodeId, parent: Option<NodeId>, out: &mut String) {
    let t = d.text(n).unwrap_or_default();
    match d.data(n) {
        NodeData::Text(_) if parent.is_some_and(|p| d.ns(p) == Some(Ns::Html) && RAW.contains(&d.tag(p).unwrap_or_default())) => out.push_str(t),
        NodeData::Text(_) => escape(out, t, false),
        NodeData::Comment(_) => {
            out.push_str("<!--");
            out.push_str(t);
            out.push_str("-->");
        }
        NodeData::Pi(_) => {
            out.push_str("<?");
            out.push_str(t);
            out.push('>');
        }
        NodeData::Doctype(_) => {
            out.push_str("<!DOCTYPE ");
            out.push_str(t.split(' ').next().unwrap_or_default());
            out.push('>');
        }
        _ => {}
    }
}

/// HTML dzieci węzła. Bez rekurencji, bo skrypt może zbudować drzewo dowolnej głębokości.
pub(crate) fn children(d: &Document, root: NodeId) -> String {
    let mut out = String::new();
    write(d, inner(d, root), root, &mut out);
    out
}

pub(crate) fn outer(d: &Document, n: NodeId) -> String {
    let mut out = String::new();
    if d.element_name(n).is_none() {
        leaf(d, n, d.parent(n), &mut out);
        return out;
    }
    open(d, n, &mut out);
    if !is_void(d, n) {
        write(d, inner(d, n), n, &mut out);
        close(d, n, &mut out);
    }
    out
}

fn is_void(d: &Document, n: NodeId) -> bool {
    d.ns(n) == Some(Ns::Html) && VOID.contains(&d.tag(n).unwrap_or_default())
}

fn close(d: &Document, n: NodeId, out: &mut String) {
    out.push_str("</");
    out.push_str(d.tag(n).unwrap_or_default());
    out.push('>');
}

fn write(d: &Document, first: Option<NodeId>, root: NodeId, out: &mut String) {
    // Otwarte elementy i następne węzły po ich zamknięciu.
    let mut stack: Vec<NodeId> = Vec::new();
    let mut at = first;
    loop {
        match at {
            Some(n) if d.element_name(n).is_some() => {
                open(d, n, out);
                if is_void(d, n) {
                    at = d.next(n);
                } else {
                    stack.push(n);
                    at = inner(d, n);
                }
            }
            Some(n) => {
                leaf(d, n, Some(*stack.last().unwrap_or(&root)), out);
                at = d.next(n);
            }
            None => {
                let Some(n) = stack.pop() else { return };
                close(d, n, out);
                at = d.next(n);
            }
        }
    }
}

/// Zapis XML dla `XMLSerializer`.
pub(crate) fn xml(d: &Document, n: NodeId) -> String {
    enum Do {
        Open(NodeId, Option<String>),
        Close(NodeId),
    }
    let mut out = String::new();
    let mut todo = vec![Do::Open(n, None)];
    while let Some(step) = todo.pop() {
        let (n, above) = match step {
            Do::Close(n) => {
                close(d, n, &mut out);
                continue;
            }
            Do::Open(n, above) => (n, above),
        };
        let mut below = above.clone();
        if d.element_name(n).is_some() {
            out.push('<');
            out.push_str(d.tag(n).unwrap_or_default());
            let own = d.ns_uri(n).map(str::to_owned);
            let declared = d.attr(n, "xmlns").is_some();
            if d.split_name(n).is_some_and(|s| s.0.is_none()) && own != above && !declared {
                out.push_str(" xmlns=\"");
                escape(&mut out, own.as_deref().unwrap_or_default(), true);
                out.push('"');
            }
            if let Some((Some(p), _)) = d.split_name(n)
                && d.attr(n, &format!("xmlns:{p}")).is_none()
            {
                out.push_str(&format!(" xmlns:{p}=\""));
                escape(&mut out, own.as_deref().unwrap_or_default(), true);
                out.push('"');
            } else {
                below = own;
            }
            for (k, v) in d.attrs(n) {
                out.push(' ');
                out.push_str(d.names.str(k));
                out.push_str("=\"");
                escape(&mut out, v, true);
                out.push('"');
            }
            if inner(d, n).is_none() {
                let html = d.ns(n) == Some(Ns::Html);
                if html && !is_void(d, n) {
                    out.push('>');
                    close(d, n, &mut out);
                } else {
                    out.push_str(if html { " />" } else { "/>" });
                }
                continue;
            }
            out.push('>');
            todo.push(Do::Close(n));
        } else if !matches!(d.data(n), NodeData::Document | NodeData::Fragment) {
            leaf(d, n, None, &mut out);
            if let NodeData::Pi(_) = d.data(n) {
                out.insert(out.len() - 1, '?');
            }
            continue;
        }
        let kids = d.contents(n).unwrap_or(n);
        todo.extend(std::iter::successors(d.last_child(kids), |&c| d.prev(c)).map(|c| Do::Open(c, below.clone())));
    }
    out
}

/// `$.xml(węzeł)`.
pub(crate) fn to_xml(vm: &mut Vm, a: Args) -> R {
    let n = arg_node(vm, &a, 0, "serializeToString' on 'XMLSerializer")?;
    let s = world(vm).doc(|d| xml(d, n));
    Ok(vm.string(s))
}
