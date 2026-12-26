//! Finds what a page will need while its HTML is still arriving.
//!
//! The parser stops at every script and layout waits for every sheet, so on its own the page would learn about its
//! files one after another. This reader runs on the thread that downloads the page and only looks at tags. It may be
//! wrong: a file fetched for nothing costs a little traffic, and one it misses is found later in the usual way.

use rf_html::start_tag;
use rf_net::{Credentials, Rank, Refer, Request, Url};
use std::{collections::HashSet, sync::Arc};

/// Connect ahead of time to at most this many servers that only have images.
const HOSTS: usize = 3;

#[derive(Debug, PartialEq)]
pub(crate) enum Ahead {
    Fetch(Request),
    Connect(Url),
}

/// What an element asks for: an address, whether the server must agree to it and get cookies, how urgent it is, and what it is for.
type Want<'a> = (&'a str, (bool, Credentials), Rank, &'static str);

/// What `<link>` needs right away. `None` as the inner value means just a connection.
pub(crate) fn link<'a>(attr: impl Fn(&str) -> Option<&'a str>) -> Option<(&'a str, Option<Want<'a>>)> {
    let get = |a: &str| attr(a).unwrap_or_default().trim();
    let (href, rel, consent) = (attr("href")?, get("rel").to_ascii_lowercase(), Credentials::of(attr("crossorigin")));
    let module = (true, Credentials::module(attr("crossorigin")));
    let has = |r: &str| rel.split_ascii_whitespace().any(|x| x == r);
    let media = get("media");
    if href.trim().is_empty() || media.eq_ignore_ascii_case("print") {
        return None;
    }
    let want = if has("stylesheet") && !has("alternate") && attr("disabled").is_none() {
        (href, consent, Rank::Now, "style")
    } else if has("modulepreload") {
        (href, module, Rank::Soon, "script")
    } else if has("preload") && media.is_empty() {
        match &*get("as").to_ascii_lowercase() {
            "style" => (href, consent, Rank::Now, "style"),
            "font" if matches!(&*get("type").to_ascii_lowercase(), "" | "font/woff2" | "font/woff" | "font/ttf" | "font/otf") => (href, (true, Credentials::Same), Rank::Soon, "font"),
            "script" => (href, consent, Rank::Soon, "script"),
            "fetch" => (href, consent, Rank::Soon, "empty"),
            "image" if attr("imagesrcset").is_none() => (href, consent, Rank::Late, "image"),
            _ => return None,
        }
    } else {
        return has("preconnect").then_some((href, None));
    };
    Some((href, Some(want)))
}

pub(crate) struct Lookahead {
    /// In whose name to ask.
    pub page: Url,
    base: Url,
    pub refer: Refer,
    within: Arc<[Url]>,
    /// Text that hasn't been read yet: a tag may be cut in half.
    left: Vec<u8>,
    /// Inside an element whose content isn't HTML: the tag that ends it.
    raw: Option<&'static str>,
    /// How deep we are in `<template>` and `<picture>`.
    templates: usize,
    pictures: usize,
    seen: HashSet<String>,
    hosts: HashSet<String>,
}

fn find(text: &[u8], what: &[u8]) -> Option<usize> {
    text.windows(what.len()).position(|w| w.eq_ignore_ascii_case(what))
}

/// The length of the tag at the start of the text, unless it is cut.
fn tag_len(text: &[u8]) -> Option<usize> {
    let mut quote = None;
    let mut value = false;
    for (i, &b) in text.iter().enumerate() {
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if value && matches!(b, b'"' | b'\'') => quote = Some(b),
            None if b == b'>' => return Some(i + 1),
            None => value = b == b'=' || value && b.is_ascii_whitespace(),
        }
    }
    None
}

impl Lookahead {
    pub fn new(base: Url, page: Url, within: Arc<[Url]>) -> Self {
        Lookahead { base, page, refer: Refer::default(), within, left: vec![], raw: None, templates: 0, pictures: 0, seen: HashSet::new(), hosts: HashSet::new() }
    }

    /// Reads the next piece of the page.
    pub fn read(&mut self, more: &[u8]) -> Vec<Ahead> {
        let mut text = std::mem::take(&mut self.left);
        text.extend_from_slice(more);
        let mut out = Vec::new();
        let mut at = 0;
        while at < text.len() {
            let rest = &text[at..];
            if let Some(end) = self.raw {
                let Some(i) = find(rest, end.as_bytes()) else {
                    // Only the part that could be the beginning of the end stays.
                    at = at.max(text.len().saturating_sub(end.len()));
                    break;
                };
                self.raw = None;
                at += i + end.len();
                continue;
            }
            let Some(i) = rest.iter().position(|&b| b == b'<') else {
                at = text.len();
                break;
            };
            at += i;
            let rest = &text[at..];
            if rest.starts_with(b"<!--") {
                self.raw = Some("-->");
                at += 2;
                continue;
            }
            let Some(&next) = rest.get(1) else { break };
            if b"<!--".starts_with(rest) {
                break;
            }
            if next != b'/' && !next.is_ascii_alphabetic() {
                at += 1;
                continue;
            }
            let Some(len) = tag_len(rest) else { break };
            self.tag(&rest[..len], &mut out);
            at += len;
        }
        text.drain(..at);
        self.left = text;
        out
    }

    fn tag(&mut self, text: &[u8], out: &mut Vec<Ahead>) {
        let name = &text[1..];
        let name = &name[..name.iter().position(|b| !(b.is_ascii_alphanumeric() || *b == b'/')).unwrap_or(name.len())];
        let is = |n: &str| name.eq_ignore_ascii_case(n.as_bytes());
        self.raw = ["</script", "</style", "</noscript", "</title", "</textarea", "</iframe", "</xmp", "</noembed", "</noframes"].into_iter().find(|e| is(&e[2..]));
        match () {
            _ if is("template") => self.templates += 1,
            _ if is("/template") => self.templates = self.templates.saturating_sub(1),
            _ if is("picture") => self.pictures += 1,
            _ if is("/picture") => self.pictures = self.pictures.saturating_sub(1),
            _ => {}
        }
        if self.templates > 0 || !["link", "script", "img", "base", "meta"].iter().any(|n| is(n)) {
            return;
        }
        let Some(tag) = start_tag(&String::from_utf8_lossy(text)) else { return };
        let attr = |a: &str| tag.attr(a);
        let consent = Credentials::of(attr("crossorigin"));
        let want = match &*tag.name {
            "base" => {
                if let Some(u) = attr("href").and_then(|h| self.base.join(h)).filter(Url::is_http) {
                    self.base = u;
                }
                None
            }
            "meta" => {
                if attr("name").is_some_and(|n| n.trim().eq_ignore_ascii_case("referrer")) {
                    self.refer = attr("content").and_then(Refer::read).unwrap_or(self.refer);
                }
                None
            }
            "link" => link(attr),
            "script" => attr("src").filter(|_| attr("nomodule").is_none()).and_then(|src| {
                let kind = attr("type").unwrap_or_default().trim().to_ascii_lowercase();
                let code = kind.is_empty() || kind.ends_with("/javascript") || kind.ends_with("/ecmascript");
                let module = kind == "module";
                let rank = if module || attr("defer").is_some() || attr("async").is_some() { Rank::Soon } else { Rank::Now };
                (code || module).then_some((src, Some((src, if module { (true, Credentials::module(attr("crossorigin"))) } else { consent }, rank, "script"))))
            }),
            // An image with variants needs the page's width, and a lazy one may never be needed. Their server will be.
            _ => attr("src").map(|src| {
                let simple = self.pictures == 0 && attr("srcset").is_none() && !attr("loading").is_some_and(|l| l.eq_ignore_ascii_case("lazy"));
                (src, simple.then_some((src, consent, Rank::Late, "image")))
            }),
        };
        let Some((href, want)) = want else { return };
        let Some(url) = self.base.join(href.trim()).filter(Url::is_http) else { return };
        if let Some((_, (cors, credentials), rank, dest)) = want {
            if self.seen.insert(url.to_string()) {
                out.push(Ahead::Fetch(Request { cors, credentials, rank, dest, awaited: rank == Rank::Now, within: self.within.clone(), refer: self.refer, ..Request::part(url, &self.page) }));
            }
        } else if url.origin() != self.page.origin() && (tag.name == "link" || self.hosts.len() < HOSTS) && self.hosts.insert(url.origin()) {
            out.push(Ahead::Connect(url));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r#"<!doctype html><title><link rel=stylesheet href=no1.css></title><base href="/dir/">
        <!-- <script src=no2.js></script> --><LINK href='a.css?x=1&amp;y=2' rel="Stylesheet"><link rel=stylesheet media=print href=no3.css>
        <script>if (a < b) document.write("<img src=no4.png>")</script><script src="b.js" data-x="a > b"></script>
        <script type=module src=https://cdn.pl/c.js></script><script nomodule src=no5.js></script><script type=text/template src=no6></script>
        <link rel=modulepreload href=d.js><link rel=preload as=font href=e.woff2 crossorigin><link rel=preload as=video href=no7>
        <template><img src=no8.png></template><noscript><img src=no9.png></noscript><link rel=preconnect href=https://f.pl>
        <img src=g.png><img loading=lazy src=https://h.pl/no10.png><picture><source><img src=no11.png></picture><img src=g.png><"#;

    #[test]
    fn finds_the_same_however_the_page_is_cut() {
        let page = Url::parse("https://a.pl/x/y").unwrap();
        for size in [1, 2, 7, 64, PAGE.len()] {
            let mut l = Lookahead::new(page.clone(), page.clone(), Arc::default());
            let found: Vec<String> = PAGE
                .as_bytes()
                .chunks(size)
                .flat_map(|c| l.read(c))
                .map(|a| match a {
                    Ahead::Fetch(r) => format!("{}{}{}", r.url, if r.cors { " cors" } else { "" }, if r.rank == Rank::Now { String::new() } else { format!(" {:?}", r.rank) }),
                    Ahead::Connect(u) => format!("+ {}", u.origin()),
                })
                .collect();
            let want = ["https://a.pl/dir/a.css?x=1&y=2", "https://a.pl/dir/b.js", "https://cdn.pl/c.js cors Soon", "https://a.pl/dir/d.js cors Soon", "https://a.pl/dir/e.woff2 cors Soon", "+ https://f.pl", "https://a.pl/dir/g.png Late", "+ https://h.pl"];
            assert_eq!(found, want, "in pieces of {size} bytes");
        }
    }
}
