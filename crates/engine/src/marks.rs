//! Marked text: the selection, `CSS.highlights`, the words from `#:~:text=` and what was found on the page.

use crate::{
    find::{Letter, fold},
    page::Page,
    text::{Piece, Pos, text_of},
};
use rf_css::{Color, Pseudo, State};
use rf_dom::NodeId;
use rf_layout::{Id, Tree};
use rf_render::Mark;
use std::collections::HashMap;

/// A place in the document as scripts write it: a node and an offset in UTF-16 units or in children.
pub(crate) type Spot = (NodeId, usize);

/// The background and, when it changes, the text colour.
type Colors = (Color, Option<Color>);

/// The selected text and the place of the caret.
type Selected = (Option<(Pos, Pos)>, Option<Spot>);

/// Marks made by scripts. Their text is looked for only after layout.
#[derive(Default)]
pub(crate) struct Marked {
    /// The range that a script selected and whether it runs backwards.
    pub chosen: Option<([Spot; 2], bool)>,
    /// The selection as scripts know it, and as they were last told that it changed.
    pub shared: Selected,
    pub heard: Selected,
    /// Where one writes in an element with `contenteditable`.
    pub caret: Option<Spot>,
    /// Named ranges, from the lowest one.
    pub named: Vec<(u64, [Spot; 2])>,
    /// They changed since the text was last marked.
    pub fresh: bool,
    /// The words that the address points to.
    pub cited: Vec<(Pos, Pos)>,
}

impl Marked {
    pub fn keep(&mut self, alive: &impl Fn(&NodeId) -> bool) {
        let whole = |ends: &[Spot; 2]| ends.iter().all(|e| alive(&e.0));
        self.chosen = self.chosen.filter(|c| whole(&c.0));
        self.caret = self.caret.filter(|c| alive(&c.0));
        self.named.retain(|r| whole(&r.1));
        self.cited.retain(|(a, b)| alive(&a.node) && alive(&b.node));
    }
}

/// The byte at which `i` UTF-16 units of the text end.
pub(crate) fn byte_of(s: &str, i: usize) -> usize {
    let mut units = 0;
    s.char_indices().find(|(_, c)| { units += c.len_utf16(); units > i }).map_or(s.len(), |c| c.0)
}

/// The same place in another version of the text, which differs in white space: the source keeps all of it and the layout collapses it.
pub(crate) fn carry(from: &str, at: usize, to: &str) -> usize {
    let solid = |c: &char| !c.is_whitespace();
    let count = from[..at].chars().filter(solid).count();
    let spaces = from[..at].chars().rev().take_while(|c| !solid(c)).count();
    let start = if count == 0 { 0 } else { to.char_indices().filter(|c| solid(&c.1)).nth(count - 1).map_or(to.len(), |(i, c)| i + c.len_utf8()) };
    start + to[start..].chars().take_while(|c| !solid(c)).take(spaces).map(char::len_utf8).sum::<usize>()
}

/// The order of the document, in which the ends of a range find the text between them.
pub(crate) struct Order {
    at: HashMap<NodeId, usize>,
    texts: Vec<(usize, NodeId, Id)>,
}

impl Order {
    pub fn new(page: &Page, tree: &Tree) -> Order {
        let at: HashMap<NodeId, usize> = page.doc.descendants(NodeId::ROOT).enumerate().map(|(i, n)| (n, i)).collect();
        let mut texts: Vec<_> = page.texts().into_iter().filter_map(|t| tree.boxes[t].node.and_then(|n| Some((*at.get(&n)?, n, t)))).collect();
        texts.sort_unstable_by_key(|t| t.0);
        Order { at, texts }
    }

    /// Whether the place `a` stands before `b`.
    pub fn comes_first(&self, a: Spot, b: Spot) -> bool {
        (self.at.get(&a.0), a.1) <= (self.at.get(&b.0), b.1)
    }

    pub fn pieces(&self, page: &Page, tree: &Tree, [a, b]: [Spot; 2]) -> Vec<(NodeId, Piece)> {
        // The first node behind a place between the children of an element.
        let behind = |(n, i): Spot| {
            let next = match page.doc.text(n) {
                Some(_) => Some(n),
                None => page.doc.children(n).nth(i).or_else(|| [n].into_iter().chain(page.doc.ancestors(n)).find_map(|n| page.doc.next(n))),
            };
            next.map_or(usize::MAX, |n| self.at.get(&n).copied().unwrap_or(usize::MAX))
        };
        let (from, to) = (behind(a), behind(b));
        let texts = self.texts[self.texts.partition_point(|t| t.0 < from)..].iter();
        texts.take_while(|t| t.0 < to || t.1 == b.0).filter_map(|&(_, n, t)| {
            let shown = text_of(tree, t);
            let at = |i: usize| page.doc.text(n).map_or(0, |d| carry(d, byte_of(d, i), shown));
            let r = (if n == a.0 { at(a.1) } else { 0 })..(if n == b.0 { at(b.1) } else { shown.len() });
            (!r.is_empty()).then_some((n, (t, r)))
        }).collect()
    }
}

impl Page {
    /// Puts together the marks of all kinds, the higher ones after the lower ones.
    pub(crate) fn remark(&mut self) {
        self.refind();
        self.marked.fresh = false;
        let mut marks = Vec::new();
        if self.marked.chosen.is_some() || !self.marked.named.is_empty() {
            let Some((tree, _)) = &self.view else { return };
            let order = Order::new(self, tree);
            if let Some((ends, back)) = self.marked.chosen {
                let pieces = order.pieces(self, tree, ends);
                self.selection = pieces.first().zip(pieces.last()).map(|((a, (_, r)), (b, (_, s)))| {
                    let (a, b) = (Pos { node: *a, at: r.start }, Pos { node: *b, at: s.end });
                    if back { (b, a) } else { (a, b) }
                });
                self.marked.chosen = None;
                (self.marked.shared, self.marked.heard) = (self.picked(), self.picked());
            }
            let named: Vec<(u64, Vec<Piece>)> = self.marked.named.iter().map(|&(name, ends)| (name, order.pieces(self, tree, ends).into_iter().map(|p| p.1).collect())).collect();
            let mut known = HashMap::new();
            for (name, pieces) in named {
                self.paint_marks(Pseudo::Highlight, name, pieces, known.entry(name).or_default(), &mut marks);
            }
        }
        let cited = self.marked.cited.iter().flat_map(|&c| self.between(c)).collect();
        self.paint_marks(Pseudo::TargetText, 0, cited, &mut HashMap::new(), &mut marks);
        let mut picked: Vec<Piece> = self.selection.map(|s| self.between(s)).unwrap_or_default();
        if let (Some(e), Some(n)) = (self.edit.as_ref().filter(|e| !e.range().is_empty()), self.state.focus)
            && let Some(rows) = self.rows(n)
        {
            let r = e.range();
            picked.push((rows.owner, self.shown(n, r.start)..self.shown(n, r.end)));
        }
        self.paint_marks(Pseudo::Selection, 0, picked, &mut HashMap::new(), &mut marks);
        // On a PDF file the marks lie over the letters, so they have to be paler.
        let pale = if self.paper.is_some() { 2 } else { 1 };
        marks.extend(self.find.marks().map(|m| Mark { color: Color { a: m.color.a / pale, ..m.color }, ..m }));
        marks.sort_by_key(|m| m.owner);
        self.marks = marks;
    }

    fn paint_marks(&mut self, which: Pseudo, name: u64, pieces: Vec<Piece>, known: &mut HashMap<NodeId, Option<Colors>>, out: &mut Vec<Mark>) {
        for (owner, r) in pieces {
            let (color, ink) = self.mark_colors(which, name, owner, known).unwrap_or((which.back(), None));
            out.push(Mark { owner, from: r.start as u32, to: r.end as u32, color, ink, tall: which == Pseudo::Selection });
        }
    }

    /// The colours that the page gives to marked text. The nearest element with a rule decides.
    fn mark_colors(&mut self, which: Pseudo, name: u64, text: Id, known: &mut HashMap<NodeId, Option<Colors>>) -> Option<Colors> {
        if !self.cascade.as_ref()?.knows(which) {
            return None;
        }
        let state = State { highlight: name, ..self.state };
        let node = self.view.as_ref()?.0.boxes[text].node?;
        let chain: Vec<NodeId> = [node].into_iter().chain(self.doc.flat_ancestors(node)).filter(|&n| self.doc.element_name(n).is_some()).collect();
        let (mut path, mut found) = (vec![], None);
        for n in chain {
            if let Some(c) = known.get(&n) {
                found = *c;
                break;
            }
            path.push(n);
            if let Some(own) = self.style_of(n)
                && let Some(s) = self.cascade.as_mut()?.pseudo(&self.doc, n, which, &own, &state)
            {
                let (back, ink) = (s.bg_color.resolve(s.color), Some(s.ink()).filter(|&c| c != own.ink()));
                // A page that changes one of the colours gives up our choice of the other one.
                if back != which.back() || ink.is_some() {
                    found = Some((if back == which.back() { Color { a: 0, ..back } } else { back }, ink));
                    break;
                }
            }
        }
        known.extend(path.into_iter().map(|n| (n, found)));
        found
    }

    /// The selection made by the user, as places in the document, when scripts don't know it yet.
    pub(crate) fn unshared(&mut self) -> Option<Option<[Spot; 2]>> {
        if self.marked.chosen.is_some() || self.picked() == self.marked.shared {
            return None;
        }
        self.marked.shared = self.picked();
        if let Some(c) = self.marked.caret {
            return Some(Some([c, c]));
        }
        Some(self.selection.and_then(|(a, b)| Some([self.spot_of(a)?, self.spot_of(b)?])))
    }

    pub(crate) fn picked(&self) -> Selected {
        (self.selection, self.marked.caret)
    }

    /// A place in the shown text as a place in the document.
    pub(crate) fn spot_of(&self, p: Pos) -> Option<Spot> {
        let (tree, _) = self.view.as_ref()?;
        let (t, data) = (self.texts().into_iter().find(|&t| tree.boxes[t].node == Some(p.node))?, self.doc.text(p.node)?);
        let shown = text_of(tree, t);
        Some((p.node, data[..carry(shown, shown.floor_char_boundary(p.at), data)].encode_utf16().count()))
    }

    /// Finds the words of a text directive, e.g. `:~:text=from,to`, and remembers them. The place of the first ones.
    pub(crate) fn cite(&mut self, directive: &str) -> Option<Pos> {
        let Some((tree, _)) = &self.view else { return None };
        // The whole text of the page, with one space between words and between paragraphs.
        let mut text: Vec<Letter> = Vec::new();
        for letter in self.stretches(tree).into_iter().flat_map(|mut s| {
            let last = s.last().map(|&(_, id, _, end)| (' ', id, end, end));
            s.extend(last);
            s
        }) {
            if letter.0 != ' ' || text.last().is_some_and(|l| l.0 != ' ') {
                text.push(letter);
            }
        }
        let words = |s: &str| {
            let s = String::from_utf8_lossy(&rf_net::percent_decode(s)).into_owned();
            s.split_whitespace().collect::<Vec<_>>().join(" ").chars().flat_map(fold).collect::<Vec<char>>()
        };
        let pos = |id: Id, at: usize| tree.boxes[id].node.map(|node| Pos { node, at });
        let mut cited = vec![];
        for d in directive.split('&').filter_map(|d| d.strip_prefix("text=")) {
            let mut parts: Vec<&str> = d.split(',').collect();
            let before = parts.first().and_then(|p| p.strip_suffix('-')).map(words);
            if before.is_some() {
                parts.remove(0);
            }
            let after = parts.last().and_then(|p| p.strip_prefix('-')).map(words);
            if after.is_some() {
                parts.pop();
            }
            let (Some(from), to) = (parts.first().map(|p| words(p)), parts.get(1).map(|p| words(p))) else { continue };
            let found = seek(&text, &from, 0).find_map(|i| {
                let lead = i - (i > 0 && text[i - 1].0 == ' ') as usize;
                if before.as_ref().is_some_and(|b| b.len() > lead || !here(&text, b, lead - b.len())) {
                    return None;
                }
                let first = i + from.len();
                let fits = |&e: &usize| after.as_ref().is_none_or(|a| here(&text, a, e + text.get(e).is_some_and(|l| l.0 == ' ') as usize));
                let e = match &to {
                    Some(to) => seek(&text, to, first).map(|e| e + to.len()).find(fits)?,
                    None => Some(first).filter(fits)?,
                };
                Some((i, e))
            });
            if let Some((i, e)) = found {
                cited.extend(pos(text[i].1, text[i].2).zip(pos(text[e - 1].1, text[e - 1].3)));
            }
        }
        self.marked.cited = cited;
        self.marked.cited.first().map(|c| c.0)
    }
}

/// Whether the words stand at this place as whole words.
fn here(text: &[Letter], words: &[char], i: usize) -> bool {
    // Chinese and Japanese have no spaces between words.
    let joined = |a: char, b: char| [a, b].iter().all(|c| c.is_alphanumeric() && *c < '\u{2E80}');
    let end = i + words.len();
    !words.is_empty()
        && end <= text.len()
        && text[i..end].iter().zip(words).all(|(t, w)| t.0 == *w)
        && (i == 0 || !joined(text[i - 1].0, words[0]))
        && (end == text.len() || !joined(words[words.len() - 1], text[end].0))
}

fn seek<'a>(text: &'a [Letter], words: &'a [char], from: usize) -> impl Iterator<Item = usize> + 'a {
    (from..text.len()).filter(move |&i| here(text, words, i))
}
