//! A PDF file as a page: a sheet of paper for every page of the file, with a picture made by the closed process of `rf-pdf`,
//! and above it the text, which nobody sees but which can be selected, copied and searched, and the links.
//!
//! The document is an ordinary one, so scrolling, zoom, the history and the marks need nothing special.

use super::{Loader, Page, escape};
use crate::{download, find::fold, input::Act, loader::Done, text::Pos};
use rf_dom::{Document, NodeId};
use rf_net::{Response, Url};
use rf_pdf::{Book, Line, Link, MOST, News, Reader, Sheet, Target, Trouble, View};
use rf_render::{Picture, Surface};
use rf_text::{Fonts, Spec, Stance, cursive};
use std::{fmt::Write, rc::Rc, sync::Arc};

/// The space around a sheet, in CSS pixels.
const GAP: f32 = 12.0;
/// CSS pixels in a point.
const POINT: f32 = 96.0 / 72.0;
/// The most pixels in the picture of a whole page. Beyond that the part in the window gets a picture of its own, and the whole
/// page a small one, for the moment before that.
const WHOLE: f32 = 4e6;
const ROUGH: f32 = 1.2e6;
/// How far from the window, in pages, the text stays laid out.
const KEPT: usize = 20;
/// Files up to this many pages can be selected as a whole.
const SELECTED: usize = 100;
/// The part of a line above its baseline, as a share of its height.
const ABOVE: f32 = 0.8;

const STYLE: &str = "<style>:root{--desk:#e4e4e1;--card:#fffffff2;--ink:#1c1c1b;--dim:#63635d;--line:#1c1c1b1c}\
@media(prefers-color-scheme:dark){:root{--desk:#1b1b1a;--card:#2b2b29f2;--ink:#ececea;--dim:#a9a9a3;--line:#ececea1c}}\
html{background:var(--desk)}body{margin:0;font-family:system-ui,sans-serif;color:var(--ink)}\
section{position:relative;overflow:hidden;background:#fff;box-shadow:0 1px 4px #0003}\
canvas,div,section>a,b{position:absolute}canvas{left:0;top:0;width:100%;height:100%;pointer-events:none}\
div{white-space:pre;line-height:1;color:transparent;transform-origin:0 80%}section>a{z-index:1}::selection{background:#3d7eff55;color:transparent}\
nav{position:fixed;right:1.2em;bottom:1.2em;display:flex;gap:.9em;padding:.45em .9em;border-radius:2em;background:var(--card);border:1px solid var(--line);color:var(--dim);user-select:none}\
nav a{color:var(--ink);text-decoration:none}nav a:hover{text-decoration:underline}main{max-width:26em;margin:22vh auto;padding:0 2em;text-align:center;line-height:1.5}main p{color:var(--dim)}main a{color:var(--ink)}</style>";

/// An open file on its way from the thread that has fetched it to the page.
pub type Opened = Result<Box<(Reader, Book)>, Trouble>;

/// Whether this is a PDF file. A file from the disk has no type, so its first bytes tell.
fn is_pdf(r: &Response) -> bool {
    match r.header("content-type") {
        Some(k) => download::is_pdf(k),
        None => r.body.starts_with(b"%PDF-"),
    }
}

/// Opens a PDF file. It takes a moment, so not on the thread that paints.
pub(crate) fn open(r: &Result<Response, String>) -> Option<Opened> {
    let r = r.as_ref().ok().filter(|r| r.status < 400 && is_pdf(r))?;
    Some(Reader::open(r.body.clone()).map(Box::new))
}

/// The page to show it in.
pub(super) fn html(url: &Url, opened: &Opened) -> String {
    let name = escape(&download::name_in(url));
    let save = format!("<a download=\"{name}\" href=\"{}\">Save</a>", escape(&Url { fragment: None, ..url.clone() }.to_string()));
    let book = match opened {
        Ok(o) => &o.1,
        Err(e) => {
            let (what, why) = match e {
                Trouble::Locked => ("This file is locked", "It opens only with a password, and Rustafari can't ask for one yet."),
                Trouble::Broken => ("This file can't be opened", "It is damaged, or it isn't a PDF file."),
                Trouble::Unsafe => ("PDF files can't be opened here", "They are read only in a sandbox, and this system doesn't let Rustafari make one."),
            };
            return format!("<!doctype html><title>{name}</title>{STYLE}<main><h3>{what}</h3><p>{why}</p>{save}</main>");
        }
    };
    let title = book.title.trim();
    let mut out = format!("<!doctype html><title>{}</title>{STYLE}<body>", if title.is_empty() { name.clone() } else { escape(title) });
    for n in 1..=book.pages.len() {
        _ = write!(out, "<section id='page={n}'><canvas></canvas></section>");
    }
    _ = write!(out, "<nav><span>1 / {}</span>{save}</nav>", book.pages.len());
    out
}

/// A picture on a sheet of paper.
struct Shown {
    view: View,
    picture: Picture,
}

/// One page of the file.
struct Leaf {
    /// Its place in the document.
    node: NodeId,
    /// Points.
    size: (f32, f32),
    top: f32,
    /// The canvas of the whole page and of the part in the window.
    canvas: [Option<NodeId>; 2],
    shown: [Option<Shown>; 2],
    /// What couldn't be painted isn't asked for again.
    failed: Option<View>,
    /// Whether the text has been asked for, and whether it lies over the picture.
    asked: bool,
    laid: bool,
    /// The text to search, a line of the page in every line, and how many times it holds what is looked for.
    text: Option<Box<str>>,
    hits: usize,
}

impl Leaf {
    fn new(node: NodeId, canvas: Option<NodeId>, size: (f32, f32)) -> Leaf {
        Leaf { node, size, top: 0.0, canvas: [canvas, None], shown: [None, None], failed: None, asked: false, laid: false, text: None, hits: 0 }
    }
}

/// What is looked for in the file. The text of a thousand pages takes a hundred times less room as plain text than as a laid out
/// page, so the search goes through the former, and only pages near the window have the latter.
#[derive(Default)]
struct Search {
    query: String,
    /// The current match: its page and its number there.
    at: Option<(usize, usize)>,
    /// Whether the window still has to go to it.
    seek: bool,
}

pub struct Paper {
    reader: Reader,
    leaves: Vec<Leaf>,
    /// CSS pixels in a point, and for which width and ratio.
    scale: f32,
    made: (f32, f32),
    /// The width of the document, with the space at the sides.
    wide: f32,
    /// The ratio at the start. The width of the window at that ratio is what the pages are fitted to.
    first: Option<f32>,
    asked: Vec<View>,
    /// The page that is being read, as the corner says it.
    at: usize,
    count: Option<NodeId>,
    search: Search,
    /// Only the first page can be shown so far.
    partial: bool,
    /// The rest never came.
    lost: bool,
    /// The whole file is selected, and this is the selection as far as the text is laid out.
    whole: Option<Option<(Pos, Pos)>>,
}

impl Paper {
    /// The first page that reaches into the window, or the last one.
    fn first(&self, y: f32) -> usize {
        self.leaves.partition_point(|l| l.top + l.size.1 * self.scale < y).min(self.leaves.len() - 1)
    }

    /// Asks for the text of pages that don't have it, from the page `from` on.
    fn read(&mut self, from: usize, wanted: impl Fn(&Leaf) -> bool) {
        let n = self.leaves.len();
        let wanted = |l: &Leaf| wanted(l) && (!self.partial || l.node == self.leaves[0].node);
        let missing: Vec<u32> = (from..n).chain(0..from).filter(|&i| !self.leaves[i].asked && wanted(&self.leaves[i])).map(|i| i as u32).collect();
        missing.iter().for_each(|&i| self.leaves[i as usize].asked = true);
        self.reader.read(missing);
    }

    /// Among the matches on the pages laid out, the number of the first one on the page `n`.
    fn before(&self, n: usize) -> usize {
        self.leaves[..n].iter().filter(|l| l.laid).map(|l| l.hits).sum()
    }

    /// The number of the current match and how many there are.
    pub(crate) fn found(&self) -> (usize, usize) {
        let all = self.leaves.iter().map(|l| l.hits).sum();
        (self.search.at.map_or(0, |(n, k)| self.leaves[..n].iter().map(|l| l.hits).sum::<usize>() + k + 1), all)
    }

    /// The current match among those on the pages laid out.
    pub(crate) fn current(&self) -> Option<usize> {
        self.search.at.filter(|&(n, _)| self.leaves[n].laid).map(|(n, k)| self.before(n) + k)
    }

    fn width(&self) -> f32 {
        self.leaves.iter().map(|l| l.size.0).fold(1.0, f32::max)
    }
}

impl Page {
    pub(super) fn bring_paper(&mut self, opened: Option<Opened>, loader: &Loader) {
        let Some(Ok(o)) = opened else { return };
        let (reader, book) = *o;
        let doc = &self.doc;
        let nodes = doc.descendants(NodeId::ROOT).filter(|&n| doc.is_html(n, "section"));
        let leaves = nodes.zip(&book.pages).map(|(node, &size)| Leaf::new(node, doc.first_child(node), size)).collect();
        let count = doc.descendants(NodeId::ROOT).filter(|&n| doc.is_html(n, "span")).last();
        reader.start(loader.teller(self.id, || Done::Paper));
        let partial = reader.data().is_none();
        self.paper = Some(Box::new(Paper { partial, lost: false, reader, leaves, scale: 0.0, made: (0.0, 0.0), wide: 0.0, first: None, asked: vec![], at: 0, count, search: Search::default(), whole: None }));
    }

    /// The file behind a link that saves it. It is here already, and the server may not give it twice.
    pub(crate) fn paper_file(&self) -> Option<(String, Vec<u8>)> {
        Some(("application/pdf".into(), self.paper.as_ref()?.reader.data()?.to_vec()))
    }

    /// Does the same as the link in the corner.
    pub fn save_paper(&self) -> Option<Act> {
        let file = self.paper_file();
        self.paper.as_ref()?;
        let link = self.doc.descendants(NodeId::ROOT).find(|&n| self.doc.attr(n, "download").is_some())?;
        self.save(link, &self.link(link)?, file)
    }

    pub(super) fn paper_picture(&self, n: NodeId) -> Option<Picture> {
        let leaves = &self.paper.as_ref()?.leaves;
        let (l, i) = leaves.iter().find_map(|l| Some((l, l.canvas.iter().position(|&c| c == Some(n))?)))?;
        Some(l.shown[i].as_ref()?.picture.clone())
    }

    /// Whether a sheet in the window is still empty.
    pub(super) fn paper_awaited(&self) -> bool {
        let Some(p) = &self.paper else { return false };
        let (y0, y1) = (self.scroll.1, self.scroll.1 + self.size.1);
        // Of a file whose rest never came nothing more is on its way.
        let coming = if p.lost { 1 } else { p.leaves.len() };
        p.leaves[..coming].iter().any(|l| l.top < y1 && l.top + l.size.1 * p.scale > y0 && l.shown[0].is_none() && l.failed.is_none())
    }

    /// Gives the sheets their sizes: whole pixels of the screen, so that the pictures lie on them without any scaling. Zoom makes
    /// them larger than the window, and only another width of the window fits them again.
    pub(super) fn lay_paper(&mut self, width: f32) {
        let Some(p) = &mut self.paper else { return };
        let (made, first) = ((width, self.ratio), *p.first.get_or_insert(self.ratio));
        if p.made == made {
            return;
        }
        let real = |(w, r): (f32, f32)| w * r;
        if (real(p.made) - real(made)).abs() > 2.0 {
            p.scale = ((real(made) / first - 2.0 * GAP) / p.width()).clamp(0.01, POINT);
            for l in &mut p.leaves {
                l.shown[1] = None;
            }
        }
        let wide = ((p.width() * p.scale * self.ratio).round() / self.ratio + 2.0 * GAP).max(width);
        // What was in the middle stays there.
        if p.wide > 0.0 {
            self.scroll.0 = ((self.scroll.0 + p.made.0 / 2.0) / p.wide * wide - width / 2.0).max(0.0);
        }
        (p.made, p.wide) = (made, wide);
        let mut top = GAP;
        for l in &mut p.leaves {
            let side = |v: f32| (v * p.scale * self.ratio).round().max(1.0) / self.ratio;
            let (w, h) = (side(l.size.0), side(l.size.1));
            let left = ((wide - w) / 2.0 * self.ratio).round() / self.ratio;
            l.top = top;
            self.doc.set_attr(l.node, "style", &format!("width:{w}px;height:{h}px;margin:{GAP}px 0 0 {left}px"));
            top += h + GAP;
        }
        let small = 13.0 * first / self.ratio;
        if let Some(b) = p.leaves.first().and_then(|l| self.doc.parent(l.node)) {
            self.doc.set_attr(b, "style", &format!("width:{wide}px;padding-bottom:{GAP}px;font-size:{small}px"));
        }
        self.dirty = true;
    }

    /// Asks for what the window is near and forgets what it has left behind.
    pub(super) fn turn_leaves(&mut self) {
        let Some(p) = &mut self.paper else { return };
        let ((x, y), (w, h), ratio) = (self.scroll, self.size, self.ratio);
        if p.scale == 0.0 {
            return;
        }
        let from = p.first(y);
        let away = |l: &Leaf| (l.top - y - h).max(y - l.top - l.size.1 * p.scale).max(0.0);
        let mut wishes: Vec<(f32, View)> = vec![];
        let (mut dropped, mut moved) = (false, vec![]);
        for (n, l) in p.leaves.iter_mut().enumerate() {
            let far = away(l);
            if far > 2.5 * h {
                dropped |= l.shown.iter_mut().fold(false, |d, s| s.take().is_some() || d);
                if l.laid && n.abs_diff(from) > KEPT && self.selection.is_none() {
                    l.laid = false;
                    let old: Vec<NodeId> = self.doc.children(l.node).filter(|&c| self.doc.is_html(c, "div") || self.doc.is_html(c, "a")).collect();
                    old.into_iter().for_each(|c| self.doc.detach(c));
                    moved.push(l.node);
                }
                continue;
            }
            if far > h || p.partial && n > 0 {
                continue;
            }
            let size = (l.size.0 * p.scale * ratio, l.size.1 * p.scale * ratio);
            let fit = |k: f32| ((size.0 * k).round().max(1.0) as u32, (size.1 * k).round().max(1.0) as u32);
            let area = size.0 * size.1;
            let small = if area > WHOLE { (ROUGH / area).sqrt() } else { 1.0 };
            let full = fit(small);
            let whole = View { page: n as u32, full, part: [0, 0, full.0, full.1] };
            if l.shown[0].as_ref().is_none_or(|s| s.view != whole) && l.failed != Some(whole) {
                wishes.push((far, whole));
            }
            if small == 1.0 {
                dropped |= l.shown[1].take().is_some();
                continue;
            }
            // The part in the window, and a larger one to paint, so that scrolling by a little needs no new picture.
            let (full, left) = (fit(1.0), (p.wide - size.0 / ratio) / 2.0);
            let part = |more: f32| {
                let cut = |a: f32, len: f32, all: u32| ((((a - more * len) * ratio).max(0.0) as u32).min(all), (((a + len + more * len) * ratio).max(0.0).ceil() as u32).min(all));
                let ((x0, x1), (y0, y1)) = (cut(x - left, w, full.0), cut(y - l.top, h, full.1));
                [x0, y0, x1 - x0, y1 - y0]
            };
            let need = part(0.0);
            let holds = |v: &View| v.full == full && v.part[0] <= need[0] && v.part[1] <= need[1] && v.part[0] + v.part[2] >= need[0] + need[2] && v.part[1] + v.part[3] >= need[1] + need[3];
            if need[2] == 0 || need[3] == 0 || l.shown[1].as_ref().is_some_and(|s| holds(&s.view)) {
                continue;
            }
            let fits = |p: &[u32; 4]| p[2] as u64 * p[3] as u64 <= MOST as u64;
            if let Some(part) = [part(0.4), part(0.1), need].into_iter().find(fits) {
                // What is being painted now is good enough if it holds what is needed.
                let view = p.asked.iter().find(|v| v.page == n as u32 && holds(v)).copied().unwrap_or(View { page: n as u32, full, part });
                if l.failed != Some(view) {
                    wishes.push((far + 0.5, view));
                }
            }
        }
        wishes.sort_by(|a, b| a.0.total_cmp(&b.0));
        let wishes: Vec<View> = wishes.into_iter().map(|w| w.1).collect();
        if wishes != p.asked {
            p.reader.draw(wishes.iter().copied());
            p.asked = wishes;
        }
        let (last, whole) = (y + 2.0 * h, p.whole.is_some());
        p.read(from.saturating_sub(1), |l| !l.laid && (whole || l.top < last && l.top + l.size.1 >= y - h));
        // The page at the middle of the window is the one that is being read.
        let middle = p.leaves[from..].iter().take_while(|l| l.top < y + h / 2.0).count();
        let at = (from + middle).clamp(1, p.leaves.len());
        if at != p.at
            && let Some(n) = p.count
        {
            p.at = at;
            let state = if p.lost { " · the rest didn't arrive" } else if p.partial { " · loading" } else { "" };
            let text = self.doc.create_text(&format!("{at} / {}{state}", p.leaves.len()));
            if let Some(old) = self.doc.first_child(n) {
                self.doc.detach(old);
            }
            self.doc.append(n, text);
            moved.push(n);
        }
        self.stale.append(&mut moved);
        if dropped && let Some((_, list)) = &mut self.view {
            list.empty();
        }
        if self.paper.as_ref().is_some_and(|p| p.search.seek) {
            self.go_to_match();
        }
        self.select_paper(false);
    }

    /// Selects the whole file. The text of the pages that have none yet comes later and joins in.
    pub(crate) fn select_paper(&mut self, start: bool) {
        let Some(p) = &mut self.paper else { return };
        if start && p.leaves.len() <= SELECTED {
            p.whole = Some(self.selection);
        } else if p.whole.is_some_and(|w| w != self.selection) {
            p.whole = None;
        } else if p.whole.is_some() {
            self.select_page();
            if let Some(p) = &mut self.paper
                && p.whole.replace(self.selection) != Some(self.selection)
            {
                self.remark();
            }
        }
    }

    /// Looks for something in the whole file, from what is in the window on.
    pub(crate) fn find_in_paper(&mut self, query: String) -> (usize, usize) {
        let y = self.scroll.1;
        let Some(p) = &mut self.paper else { return (0, 0) };
        p.leaves.iter_mut().for_each(|l| l.hits = count(l.text.as_deref(), &query));
        p.search = Search { query, ..Search::default() };
        if p.search.query.is_empty() {
            return (0, 0);
        }
        let from = p.first(y);
        p.read(from, |l| l.text.is_none());
        self.step_in_paper(0)
    }

    /// Goes to the next match, to the previous one, or to the first one from the window on.
    pub(crate) fn step_in_paper(&mut self, step: isize) -> (usize, usize) {
        let y = self.scroll.1;
        let Some(p) = &self.paper else { return (0, 0) };
        let (now, all) = p.found();
        if all == 0 {
            return (0, 0);
        }
        let to = if p.search.at.is_some() {
            (now as isize - 1 + step).rem_euclid(all as isize) as usize
        } else {
            let from = p.first(y);
            let start = p.before(from);
            let own = self.find.hits().get(start..start + if p.leaves[from].laid { p.leaves[from].hits } else { 0 }).unwrap_or_default();
            let above = own.iter().take_while(|h| self.spot(h[0].owner, h[0].from).is_some_and(|(r, _)| r.y1 < y)).count();
            (p.leaves[..from].iter().map(|l| l.hits).sum::<usize>() + above) % all
        };
        let Some(p) = &mut self.paper else { return (0, 0) };
        let (mut n, mut k) = (0, to);
        while k >= p.leaves[n].hits {
            k -= p.leaves[n].hits;
            n += 1;
        }
        (p.search.at, p.search.seek) = (Some((n, k)), true);
        let found = p.found();
        self.go_to_match();
        found
    }

    /// Brings the current match into the window. A page without its text comes there first, and the rest follows with the text.
    fn go_to_match(&mut self) {
        let behind = self.behind();
        let Some(p) = &mut self.paper else { return };
        let Some((n, _)) = p.search.at else { return };
        let l = &p.leaves[n];
        if !l.laid {
            let (top, bottom) = (l.top, l.top + l.size.1 * p.scale);
            if bottom < self.scroll.1 || top > self.scroll.1 + self.size.1 {
                self.scroll.1 = top;
                self.glide = None;
            }
        } else if !behind {
            p.search.seek = false;
            let i = p.current().unwrap_or(0);
            self.bring_match(i);
        }
    }

    /// How many bytes its pictures take.
    pub(super) fn paper_bytes(&self) -> usize {
        let shown = self.paper.iter().flat_map(|p| &p.leaves).flat_map(|l| l.shown.iter().flatten());
        shown.map(|s| 4 * s.view.part[2] as usize * s.view.part[3] as usize).sum()
    }

    pub(super) fn rest_paper(&mut self) {
        if let Some(p) = &mut self.paper {
            p.leaves.iter_mut().for_each(|l| l.shown = [None, None]);
            p.asked.clear();
            p.reader.draw([]);
        }
    }

    /// Takes the pictures and the text that have come.
    pub(super) fn paper_news(&mut self) -> bool {
        let news = self.paper.as_ref().map(|p| p.reader.news()).unwrap_or_default();
        let any = !news.is_empty();
        for n in news {
            match n {
                News::Picture(view, pixels) => self.paper_painted(view, pixels),
                News::Sheet(n, s) => self.paper_read(n as usize, s),
                News::Whole(book) => self.paper_whole(book.ok()),
            }
        }
        any
    }

    /// The rest of the file has come. Now it is certain how many pages there are and how large.
    fn paper_whole(&mut self, book: Option<Book>) {
        let Some(p) = &mut self.paper else { return };
        // What stands in the corner is written anew.
        p.at = 0;
        self.repaint = true;
        let Some(book) = book else {
            p.lost = true;
            return;
        };
        p.partial = false;
        p.asked.clear();
        let doc = &mut self.doc;
        for l in p.leaves.drain(book.pages.len().min(p.leaves.len())..) {
            doc.detach(l.node);
        }
        let same = p.leaves.len() == book.pages.len() && p.leaves.iter().zip(&book.pages).all(|(l, s)| l.size == *s);
        let last = p.leaves[p.leaves.len() - 1].node;
        let (body, nav) = (doc.parent(last), doc.next(last));
        for n in p.leaves.len()..book.pages.len() {
            let Some(body) = body else { break };
            let node = doc.create_element("section");
            doc.set_attr(node, "id", &format!("page={}", n + 1));
            let canvas = doc.create_element("canvas");
            doc.append(node, canvas);
            doc.insert_before(body, node, nav);
            p.leaves.push(Leaf::new(node, Some(canvas), book.pages[n]));
        }
        for (l, &size) in p.leaves.iter_mut().zip(&book.pages) {
            if l.size != size {
                (l.size, l.shown) = (size, [None, None]);
            }
            l.failed = None;
        }
        // The links of the first page may lead to those that weren't there.
        let l = &mut p.leaves[0];
        (l.laid, l.text, l.hits) = (false, None, 0);
        let old: Vec<NodeId> = doc.children(l.node).filter(|&c| !doc.is_html(c, "canvas")).collect();
        old.into_iter().for_each(|c| doc.detach(c));
        self.stale.push(l.node);
        if !same {
            (p.made, p.wide) = ((0.0, 0.0), 0.0);
            self.dirty = true;
        }
        if !p.search.query.is_empty() {
            p.read(0, |l| l.text.is_none());
        }
        if !book.title.trim().is_empty() {
            self.title = book.title.trim().into();
        }
    }

    fn paper_painted(&mut self, view: View, pixels: Option<Arc<rf_render::Pixels>>) {
        let Some(p) = &mut self.paper else { return };
        // Whoever has scrolled on by now gets the right one in a moment.
        let wanted = p.asked.iter().position(|v| *v == view).map(|i| p.asked.remove(i)).is_some();
        let (Some(l), true) = (p.leaves.get_mut(view.page as usize), wanted) else { return };
        let Some(px) = pixels else {
            l.failed = Some(view);
            return;
        };
        let surface = Surface::new(px.w, px.h, true);
        surface.replace(px);
        let i = usize::from(view.part != [0, 0, view.full.0, view.full.1]);
        if i == 1 {
            let (sheet, first) = (l.node, l.canvas[0]);
            let c = *l.canvas[1].get_or_insert_with(|| {
                let c = self.doc.create_element("canvas");
                self.doc.insert_before(sheet, c, first.and_then(|c| self.doc.next(c)));
                self.stale.push(sheet);
                c
            });
            // Shares of the sheet, which stay right whatever the zoom is.
            let part = |v: u32, of: u32| v as f64 * 100.0 / of as f64;
            let ([x, y, w, h], (fw, fh)) = (view.part, view.full);
            self.doc.set_attr(c, "style", &format!("left:{}%;top:{}%;width:{}%;height:{}%", part(x, fw), part(y, fh), part(w, fw), part(h, fh)));
            self.restyle.push(c);
        }
        l.shown[i] = Some(Shown { view, picture: Picture::Canvas(Rc::new(surface)) });
        if let Some((_, list)) = &mut self.view {
            list.empty();
        }
    }

    fn paper_read(&mut self, n: usize, sheet: Sheet) {
        let ((_, y), (_, h)) = (self.scroll, self.size);
        let (Some(p), Some(fonts)) = (&mut self.paper, self.fonts.clone()) else { return };
        let (from, scale) = (p.first(y), p.scale);
        let Some(l) = p.leaves.get_mut(n) else { return };
        l.asked = false;
        if l.text.is_none() {
            let words = |l: &Line| l.words.iter().flat_map(|w| w.text.chars()).flat_map(fold).chain(['\n']).collect::<String>();
            l.text = Some(sheet.lines.iter().map(words).collect());
            l.hits = count(l.text.as_deref(), &p.search.query);
        }
        let near = l.top < y + 3.0 * h && l.top + l.size.1 * scale > y - 2.0 * h || n.abs_diff(from) <= 1;
        if l.laid || !(near || p.whole.is_some()) {
            return;
        }
        l.laid = true;
        let l = &p.leaves[n];
        let (node, doc) = (l.node, &mut self.doc);
        sheet.lines.iter().for_each(|l| write_line(doc, node, l, scale, &fonts));
        // Where links of this page lead: the page, the name of the place, and how far down it is.
        let mut places: Vec<(NodeId, String, f32)> = vec![];
        let share = |v: f32, of: f32| v * 100.0 / of;
        for Link { place: [x, y, w, h], to } in &sheet.links {
            let href = match to {
                Target::Url(u) => u.clone(),
                Target::Page(page, y) => {
                    let Some(to) = p.leaves.get(*page as usize) else { continue };
                    places.push((to.node, format!("p{}-{}", page + 1, y.round()), share(*y, to.size.1)));
                    format!("#{}", places.last().unwrap().1)
                }
            };
            let (w0, h0) = l.size;
            let style = format!("left:{}%;top:{}%;width:{}%;height:{}%", share(*x, w0), share(*y, h0), share(*w, w0), share(*h, h0));
            plant(doc, node, "a", &[("href", &href), ("style", &style)]);
        }
        self.stale.push(node);
        for (to, id, y) in places {
            if !doc.children(to).any(|c| doc.attr(c, "id") == Some(&id)) {
                plant(doc, to, "b", &[("id", &id), ("style", &format!("top:{y}%"))]);
                self.stale.push(to);
            }
        }
    }
}

/// How many times the text holds the words, as [`Page::refind`] counts them.
fn count(text: Option<&str>, query: &str) -> usize {
    if query.is_empty() { 0 } else { text.map_or(0, |t| t.matches(query).count()) }
}

/// Adds an element.
fn plant(doc: &mut Document, to: NodeId, tag: &str, attrs: &[(&str, &str)]) -> NodeId {
    let n = doc.create_element(tag);
    attrs.iter().for_each(|(a, v)| doc.set_attr(n, a, v));
    doc.append(to, n);
    n
}

/// Writes a line so that every word lies over its picture. The fonts of the file aren't fonts for a page, so another one is
/// stretched to the same width by the space between the letters. Joined letters take no such space, so their whole line is stretched.
fn write_line(doc: &mut Document, sheet: NodeId, l: &Line, k: f32, fonts: &Fonts) {
    let (size, family) = (l.size * k, if l.look.mono { "monospace" } else if l.look.serif { "serif" } else { "sans-serif" });
    let families = [family.into()];
    let stance = if l.down { Stance::Mixed } else { Stance::default() };
    let spec = Spec { families: &families, size, stance, ..Spec::default() };
    let width = |s: &str| fonts.width(s, &spec);
    let (x, y) = if l.down { (l.at.0 * k - size / 2.0, l.at.1 * k) } else { (l.at.0 * k, l.at.1 * k - ABOVE * size) };
    let mut style = format!("left:{x:.2}px;top:{y:.2}px;font:{size:.2}px/1 {family}");
    if l.rtl {
        style += ";direction:rtl";
    }
    let natural: Vec<f32> = l.words.iter().map(|w| width(&w.text)).collect();
    let joined = !l.down && l.words.iter().any(|w| w.text.chars().any(cursive));
    let fit = if joined { (l.width * k / natural.iter().sum::<f32>()).clamp(0.2, 5.0) } else { 1.0 };
    if l.down {
        style += ";writing-mode:vertical-rl";
    } else if joined || l.way.1.abs() > 1e-3 || l.way.0 < 0.0 {
        let (a, b) = l.way;
        _ = write!(style, ";transform:matrix({},{},{},{a},0,0)", a * fit, b * fit, -b);
    }
    let line = plant(doc, sheet, "div", &[("style", &style)]);
    // Where a word starts, and where the line ends.
    let start = |i: usize| l.words.get(i).map_or(l.width, |w| w.at) * k / fit;
    let (mut i, mut pen) = (0, 0.0);
    while i < l.words.len() {
        // As many words as one spacing suits.
        let (mut end, mut best) = (i + 1, 0.0);
        let (mut sum, mut letters) = (0.0, 0);
        for j in i..l.words.len() {
            sum += natural[j];
            letters += l.words[j].text.chars().count();
            let spacing = (start(j + 1) - start(i) - sum) / letters.max(1) as f32;
            let (mut at, mut worst) = (start(i), 0f32);
            for m in i..=j {
                worst = worst.max((at - start(m)).abs());
                at += natural[m] + spacing * l.words[m].text.chars().count() as f32;
            }
            if j > i && (joined || worst > 0.2 * size) {
                break;
            }
            (end, best) = (j + 1, spacing);
        }
        let spacing = best.max(-0.45 * size);
        let text: String = l.words[i..end].iter().map(|w| &*w.text).collect();
        let shift = start(i) - pen;
        // The space after a word of joined letters makes up for what the stretching of the line has left.
        let letters = text.chars().count() as f32;
        let mut style = if joined && text.ends_with(' ') { format!("word-spacing:{:.3}px", best * letters) } else { format!("letter-spacing:{spacing:.3}px") };
        if shift.abs() > 0.05 {
            _ = write!(style, ";margin-inline-start:{shift:.2}px");
        }
        let (span, text) = (plant(doc, line, "span", &[("style", &style)]), doc.create_text(&text));
        doc.append(span, text);
        pen = if joined { start(end) } else { start(i) + natural[i..end].iter().sum::<f32>() + spacing * letters };
        i = end;
    }
}
