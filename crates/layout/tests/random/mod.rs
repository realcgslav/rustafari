//! Random documents and random changes to them, for tests that compare a page brought up to date with one made from nothing.

use rf_css::{Cascade, Sheet, State};
use rf_dom::{Document, NodeId};
use rf_layout::{Changes, Natural, Old, Tree, containers, layout};
use rf_text::Fonts;
use std::rc::Rc;

/// Rules that random elements get. Together they reach every kind of layout and every way in which one box can matter to another.
const RULES: &[&str] = &[
    // Sizes, margins and percentages.
    "width: 60%", "width: 130px", "height: 50%", "height: 70px", "min-height: 40px", "max-width: 200px", "width: fit-content", "width: min-content", "aspect-ratio: 2",
    "margin: 12px 0", "margin: -9px 0 15px", "margin: 20px auto", "margin-top: 10%", "padding: 7px", "padding-top: 5%", "border: 3px solid", "box-sizing: border-box; width: 100%", "overflow: hidden", "overflow: auto; height: 60px",
    "height: 100%", "max-height: 30px", "display: flow-root", "height: 0", "margin-bottom: 30px", "min-width: 90%", "justify-self: center; width: 80px",
    // Text.
    "font-size: 20px", "line-height: 30px", "text-indent: 15px", "white-space: pre-wrap", "text-align: center", "text-align: justify", "letter-spacing: 1px", "text-transform: uppercase", "direction: rtl", "text-wrap: balance",
    "display: inline-block", "display: inline", "display: block", "display: none", "display: contents", "vertical-align: top", "vertical-align: 8px", "hyphens: auto", "word-break: break-all", "text-box: trim-both cap alphabetic", "color: red", "background: #eee", "visibility: hidden",
    "text-overflow: ellipsis; overflow: hidden; white-space: nowrap",
    // Floats.
    "float: left", "float: right", "float: left; width: 80px; height: 60px", "float: right; width: 30%", "clear: both", "clear: left", "shape-outside: circle(); float: left; width: 50px; height: 50px",
    // Out of flow, relative and sticky.
    "position: relative", "position: relative; top: 5px; left: 3%", "position: relative; top: 10%", "position: absolute", "position: absolute; top: 4px; right: 6px", "position: absolute; inset: 10%", "position: absolute; bottom: 0; width: 50%",
    "position: fixed", "position: fixed; right: 0; bottom: 5px", "position: sticky; top: 0", "transform: translate(3px)", "will-change: transform", "contain: layout", "contain: paint", "contain: size", "position: absolute; justify-self: center; align-self: end",
    // Flexible boxes and grids.
    "display: flex", "display: flex; flex-wrap: wrap", "display: flex; flex-direction: column", "display: flex; flex-direction: column; height: 150px", "display: inline-flex; align-items: baseline", "display: flex; align-items: last baseline",
    "flex: 1", "flex: 1 0 50px", "align-self: center", "order: -1", "display: flex; gap: 5px; justify-content: space-between",
    "display: grid", "display: grid; grid-template-columns: 1fr 2fr", "display: grid; grid-template-columns: repeat(auto-fill, minmax(70px, 1fr)); gap: 4px", "display: grid; grid-template: 'a b' auto 'c c' 40px / 1fr auto",
    "display: grid; grid-template-columns: subgrid; grid-column: 1 / -1", "display: grid; grid-template-rows: subgrid; grid-row: span 2", "grid-column: span 2", "grid-area: c", "display: grid; align-items: baseline", "display: grid; height: 120px; align-content: space-around",
    "display: grid-lanes; grid-template-columns: 1fr 1fr", "position: absolute; grid-area: b", "align-self: last baseline", "position: relative; display: grid; grid-template-columns: 60px 1fr",
    // Tables.
    "display: table", "display: table; border-collapse: collapse", "display: table-row", "display: table-cell", "display: table-cell; vertical-align: middle; border: 2px solid", "display: table-caption", "display: table; width: 100%; table-layout: fixed",
    "display: table-row-group", "display: table-cell; vertical-align: bottom; height: 60px", "display: inline-table",
    // Columns, clamping, containers and anchors.
    "columns: 2", "columns: 3; height: 80px", "columns: 2; column-rule: 1px solid; position: relative", "column-span: all", "break-inside: avoid", "break-before: column",
    "display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 2; overflow: hidden", "max-lines: 3; continue: collapse", "container-type: inline-size", "container-type: size; height: 90px",
    "anchor-name: --a", "position: absolute; position-anchor: --a; top: anchor(bottom); left: anchor(left)", "position: absolute; position-anchor: --a; position-area: right; position-visibility: anchors-visible",
    "position: absolute; position-anchor: --a; bottom: anchor(top); min-height: 200px; position-try-fallbacks: --less", "position: absolute; position-anchor: --a; top: anchor(bottom); height: 90px; position-try-fallbacks: flip-block, --less",
    // Sizes that depend on each other.
    "display: flex; height: 100%", "height: 90px; width: min-content", "height: 60px; width: fit-content", "aspect-ratio: 1", "flex: 1 0 auto; min-height: 50px", "min-width: fit-content",
    // Lists and numbers.
    "display: list-item; list-style: decimal", "display: list-item; list-style: inside disc", "counter-increment: n", "counter-reset: n", "counter-reset: list-item 7", "counter-increment: list-item 2", "counter-set: n 9", "contain: style", "display: list-item; margin-left: 30px", "align-content: center; height: 80px",
];

/// Rules that switch parts of the reuse off or reach deep into the content, so only some documents have them.
const RARE: &[&str] = &["writing-mode: vertical-rl", "writing-mode: vertical-lr; height: 90px", "text-emphasis: dot", "display: ruby", "display: ruby-text", "direction: ltr; unicode-bidi: plaintext"];

const TAGS: &[&str] = &["div", "div", "p", "span", "b", "i", "section", "ul", "li", "table", "tr", "td", "img", "input", "button", "select", "textarea", "fieldset", "legend", "br", "slot", "h1", "ol", "caption", "q"];
const WORDS: &[&str] = &["a", "some words", " longer text that has to break into several lines ", "x ", " y", "\n", "extraordinary", "ab cd ef gh ij kl mn op qr st uv wx yz"];

pub fn dump(doc: &Document, n: NodeId) -> String {
    let inside: String = doc.children(n).map(|c| dump(doc, c)).collect();
    match (doc.text(n), doc.element_name(n)) {
        (Some(t), _) => t.to_owned(),
        (_, Some(_)) => {
            let attrs: String = ["class", "style", "value", "width", "height", "colspan", "rowspan"].iter().filter_map(|a| doc.attr(n, a).filter(|v| !v.is_empty()).map(|v| format!(" {a}='{v}'"))).collect();
            let tag = doc.tag(n).unwrap_or_default();
            format!("\n<{tag} n={n:?}{attrs}>{inside}</{tag}>")
        }
        _ => inside,
    }
}

struct Random(u64);

impl Random {
    fn next(&mut self, n: usize) -> usize {
        (self.0 ^= self.0 << 13, self.0 ^= self.0 >> 7, self.0 ^= self.0 << 17);
        (self.0 >> 11) as usize % n
    }
    fn of<'a>(&mut self, l: &[&'a str]) -> &'a str {
        l[self.next(l.len())]
    }
}

/// What the documents are like.
#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq)]
pub enum Sort {
    Usual,
    /// With [`RARE`] rules.
    Rare,
    /// Without what always needs the whole page, and with most changes inside elements that they can't get out of.
    Closed,
}

fn style(r: &mut Random, sort: Sort) -> String {
    let wide = |rule: &str| ["anchor", "clamp", "max-lines"].iter().any(|w| rule.contains(w));
    let one = |r: &mut Random| match sort {
        Sort::Rare if r.next(6) == 0 => r.of(RARE),
        Sort::Closed => std::iter::repeat_with(|| r.of(RULES)).find(|l| !wide(l)).unwrap(),
        _ => r.of(RULES),
    };
    (0..r.next(4)).map(|_| one(r)).collect::<Vec<_>>().join("; ")
}

/// Elements that changes can't get out of.
const CLOSED: &str = "<p>some <b style='position: absolute; top: 90px; left: 40px; width: 200px'>words <i>and <u>others</u></i></b> after</p><div><div style='position: absolute'><p>a</p><p>b</p></div><input value='ab cd'></div>
    <section style='width: 80px; height: 60px; overflow: auto'>some <span>longer</span> text <div>and more</div></section><textarea>ab</textarea>";

/// Rules that get added to an element, so that little about it changes.
const LITTLE: &[&str] = &["top: 7px", "left: 5px; width: 90px", "height: 44px", "right: 0; bottom: 9px", "z-index: 2", "opacity: 0.5", "background: #fcc", "color: blue", "min-width: 120px", "display: none", "display: block"];

fn element(doc: &mut Document, r: &mut Random, sort: Sort) -> NodeId {
    let tag = r.of(TAGS);
    let n = doc.create_element(tag);
    doc.set_attr(n, "style", &style(r, sort));
    doc.set_attr(n, "class", r.of(&["", "", "", "one", "two", "three", "l", "f"]));
    if tag == "img" {
        doc.set_attr(n, "width", r.of(&["20", "60"]));
        doc.set_attr(n, "height", "30");
    }
    if tag == "td" && r.next(4) == 0 {
        doc.set_attr(n, r.of(&["colspan", "rowspan"]), "2");
    }
    n
}

pub fn elements(doc: &Document) -> Vec<NodeId> {
    doc.descendants(NodeId::ROOT).filter(|&n| doc.element_name(n).is_some() && !["html", "head"].iter().any(|t| doc.is_html(n, t))).collect()
}

/// One random change of the document. Notes the elements to look at again.
fn change(doc: &mut Document, r: &mut Random, sort: Sort, seen: &mut Changes) {
    let all = elements(doc);
    let (mut n, m) = (all[r.next(all.len())], all[r.next(all.len())]);
    if sort == Sort::Closed && r.next(5) != 0 {
        let closed = |n: NodeId| doc.attr(n, "style").is_some_and(|s| s.contains("absolute") || s.contains("fixed") || s.contains("width: 80px; height")) || doc.is_editable(n);
        let inside: Vec<NodeId> = all.iter().copied().filter(|&n| closed(n) || doc.ancestors(n).any(closed)).collect();
        n = if inside.is_empty() { n } else { inside[r.next(inside.len())] };
    }
    let body = doc.is_html(n, "body");
    let texts: Vec<NodeId> = doc.descendants(NodeId::ROOT).filter(|&t| doc.text(t).is_some()).collect();
    let mut note = |n: NodeId, deep: bool| {
        let set = if deep { &mut seen.deep } else { &mut seen.nodes };
        set.insert(n);
    };
    let what = r.next(12);
    if (3..=10).contains(&what) || doc.is_editable(n) {
        seen.looks = false;
    }
    match what {
        0..=2 => {
            let little = sort == Sort::Closed && r.next(3) != 0;
            let new = if little { format!("{}; {}", doc.attr(n, "style").unwrap_or_default(), r.of(LITTLE)) } else { style(r, sort) };
            doc.set_attr(n, "style", &new);
            note(n, r.next(2) == 0);
        }
        3 | 4 => {
            let e = element(doc, r, sort);
            let t = doc.create_text(r.of(WORDS));
            doc.append(e, t);
            doc.append(n, e);
            note(n, false);
        }
        5 if !body => {
            let e = element(doc, r, sort);
            let parent = doc.parent(n).unwrap();
            doc.insert_before(parent, e, Some(n));
            note(parent, false);
        }
        6 | 7 if !body && all.len() > 25 => {
            note(doc.parent(n).unwrap(), false);
            doc.detach(n);
        }
        8 if !body && !doc.contains(n, m) => {
            note(doc.parent(n).unwrap(), false);
            note(m, false);
            note(n, true);
            doc.detach(n);
            doc.append(m, n);
        }
        9 => {
            let t = doc.create_text(r.of(WORDS));
            doc.append(n, t);
            note(n, false);
        }
        10 if !texts.is_empty() => {
            let t = texts[r.next(texts.len())];
            doc.set_text(t, r.of(WORDS));
            note(doc.parent(t).unwrap(), false);
        }
        _ if doc.is_editable(n) => {
            doc.set_attr(n, "value", r.of(WORDS));
            note(n, true);
        }
        _ => {
            doc.set_attr(n, "class", r.of(&["", "one", "two", "three", "l", "f"]));
            note(n, r.next(2) == 0);
        }
    }
}

/// Elements whose size as a container is not the one that the styles counted on.
fn turned(old: &rf_css::Containers, new: &rf_css::Containers) -> Vec<NodeId> {
    let same = |n: &NodeId| old.get(n).zip(new.get(n)).is_some_and(|(a, b)| a.size == b.size);
    old.keys().chain(new.keys()).filter(|n| !same(n)).copied().collect()
}

thread_local!(pub static FONTS: Fonts = Fonts::system());

pub struct Look {
    pub size: (f32, f32),
    /// Whether some first letters have a style of their own.
    pub letters: bool,
}

impl Look {
    pub fn layout(&self, doc: &Document, old: Option<(Tree, Option<&Changes>)>, containers: &mut rf_css::Containers) -> Option<Tree> {
        const CSS: &str = "@position-try --less { min-height: 20px; height: 20px } body { margin: 8px; font: 10px/15px Arial } .one::before { content: 'before '; display: block } .two::after { content: counter(n) ' ' open-quote; float: right } .two::before { content: counters(n, '.') close-quote } .three { counter-reset: n 4 } .three::before { content: counters(n, '.') }
            LETTERS @container (width > 150px) { b, p { padding: 4px; font-size: 13px } } @container (height > 60px) { i { display: block } }";
        let mut c = Cascade::new(vec![Rc::new(Sheet::parse(CSS.replace("LETTERS", if self.letters { ".l::first-letter { initial-letter: 2 } .f::first-letter { font-size: 25px; float: left }" } else { "" })))], self.size, doc.quirks);
        c.measure = Some(Rc::new(|s| FONTS.with(|f| rf_layout::font_units(f, s))));
        c.containers = std::mem::take(containers);
        let natural = |n: NodeId, _: Option<&str>| Some(Natural::fixed(doc.attr(n, "width")?.parse().ok()?, doc.attr(n, "height")?.parse().ok()?));
        let outline = |_: Option<NodeId>, _: &rf_css::Style, o: &rf_layout::Outlined| Some(vec![[0.0, 0.0, o.size.0, o.size.1]]);
        let out = FONTS.with(|fonts| layout(doc, &mut c, &State::default(), fonts, &natural, &outline, &|_| (0.0, 0.0), old.map(|(tree, changes)| Old { tree, changes, void: false, rest: None })));
        *containers = c.containers;
        out
    }
}

/// The document of a seed after some rounds of changes, the size of the window and whether containers were measured.
pub struct Case {
    pub doc: Document,
    r: Random,
    pub look: Look,
    sort: Sort,
    contained: bool,
    /// What the last round changed. `None` when it could be anything.
    pub changes: Option<Changes>,
}

impl Case {
    pub fn new(seed: u64, sort: Sort) -> Case {
        let mut r = Random(seed * 7919 + 12345);
        let quirks = if r.next(5) == 0 { "" } else { "<!doctype html>" };
        let mut doc = rf_html::parse(&format!("{quirks}<body><div>text</div>{}", if sort == Sort::Closed { CLOSED } else { "" }));
        (0..30).for_each(|_| change(&mut doc, &mut r, sort, &mut Changes::default()));
        Case { doc, r, look: Look { size: (400.0, 300.0), letters: sort != Sort::Closed || seed.is_multiple_of(3) }, sort, contained: false, changes: None }
    }

    pub fn step(&mut self) {
        let r = &mut self.r;
        let mut changes = Changes { looks: true, ..Changes::default() };
        (0..1 + r.next(2)).for_each(|_| change(&mut self.doc, r, self.sort, &mut changes));
        let resized = r.next(15) == 0;
        if resized {
            self.look.size.0 = [400.0, 330.0, 517.0][r.next(3)];
        }
        self.contained = r.next(3) == 0;
        self.changes = Some(changes).filter(|_| r.next(6) != 0 && !resized);
    }

    /// Lays the page out again after a step.
    pub fn follow(&mut self, old: Option<Tree>, around: &mut rf_css::Containers) -> Option<Tree> {
        if self.contained {
            let new = old.as_ref().map(containers).unwrap_or_default();
            self.changes.iter_mut().for_each(|c| c.deep.extend(turned(around, &new)));
            *around = new;
        }
        self.look.layout(&self.doc, old.map(|t| (t, self.changes.as_ref())), around)
    }
}
