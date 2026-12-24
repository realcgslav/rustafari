//! Skąd dokąd sięga linia z `text-decoration` w każdym wierszu.

use crate::list::Builder;
use rf_css::{Len, Style, style::{LineStyle, SkipSpaces}};
use rf_layout::{Frag, Id, Kind, Tree};
use std::collections::HashMap;

pub(crate) type Span = (f32, f32);
/// Wiersz: pudełko z tekstem i numer.
type Row = (Id, usize);

/// Zakres linii jednego elementu w jednym wierszu.
#[derive(Clone, Copy)]
pub(crate) struct Reach {
    /// Tekst elementu bez żadnych poprawek. Skrajne kawałki rysują to, co wystaje poza niego.
    text: Span,
    /// Zakres po pominięciu odstępów i po `text-decoration-inset`.
    pub line: Span,
}

#[derive(Default)]
pub(crate) struct Reaches {
    known: HashMap<(Id, Row), Reach>,
    /// Ucięcia elementów z `text-decoration-inset`: pierwszy i ostatni wiersz oraz długość całego tekstu.
    whole: HashMap<(Id, Id), (Row, Row, f32)>,
}

const NONE: Span = (f32::INFINITY, f32::NEG_INFINITY);

fn join(a: Span, b: Span) -> Span {
    (a.0.min(b.0), a.1.max(b.1))
}

/// Whether a piece of text starts or ends with a space.
fn spaced(tree: &Tree, f: &Frag) -> bool {
    let Frag::Text { owner, runs, .. } = f else { return false };
    let Kind::Text(src) = &tree.boxes[*owner].kind else { return false };
    let space = |g: Option<&rf_text::Glyph>| g.and_then(|g| src.get(g.cluster as usize..)?.chars().next()).is_some_and(char::is_whitespace);
    space(runs.first().and_then(|r| r.glyphs.first())) || space(runs.last().and_then(|r| r.glyphs.last()))
}

/// A plain underline lies exactly under its text, whatever else is in the row.
pub(crate) fn plain(tree: &Tree, s: &Style, f: &Frag) -> Option<Span> {
    let Frag::Text { x, w, .. } = f else { return None };
    let straight = matches!(s.decoration_style, LineStyle::Solid | LineStyle::Double) && s.rare.decoration_inset == Some((Len::ZERO, Len::ZERO));
    (straight && s.rare.skip_spaces != SkipSpaces::All && !spaced(tree, f)).then_some((*x, x + w))
}

impl Builder<'_> {
    fn decorates(&self, id: Id, text: Id) -> bool {
        std::iter::successors(self.decorated[text], |d| self.outer_line.get(d).copied()).any(|d| d == id)
    }

    /// Odcinki tekstu bez odstępów. Sąsiednie litery są jednym odcinkiem.
    fn words(&self, frag: &Frag) -> Vec<Span> {
        let Frag::Text { owner, x, runs, .. } = frag else { return Vec::new() };
        let b = &self.tree.boxes[*owner];
        let Kind::Text(src) = &b.kind else { return Vec::new() };
        let mut out: Vec<Span> = Vec::new();
        let mut open = false;
        for g in runs.iter().flat_map(|r| &r.glyphs) {
            if src.get(g.cluster as usize..).and_then(|t| t.chars().next()).is_some_and(char::is_whitespace) {
                open = false;
                continue;
            }
            let (from, to) = (x + g.x, x + g.x + g.advance);
            match out.last_mut().filter(|_| open) {
                Some(last) => *last = join(*last, (from, to)),
                None => out.push((from, to)),
            }
            open = true;
        }
        // Rozstrzelenie za ostatnią literą też jest odstępem.
        out.iter_mut().for_each(|s| s.1 -= b.style.letter_gap().clamp(0.0, s.1 - s.0));
        out
    }

    /// Tekst elementu `id` w wierszu i zakres po pominięciu odstępów na krańcach wiersza.
    fn text_span(&self, id: Id, (holder, line): Row) -> (Span, Span) {
        let frags = &self.tree.boxes[holder].lines[line].frags;
        // Odstęp, który zniknął na końcu wiersza, zostaje kawałkiem bez szerokości.
        let mine = |f: &&Frag| matches!(f, Frag::Text { owner, w, .. } if *w > 0.0 && self.decorates(id, *owner));
        let text = frags.iter().filter(mine).fold(NONE, |a, f| if let Frag::Text { x, w, .. } = f { join(a, (*x, x + w)) } else { a });
        let s = &self.tree.boxes[id].style;
        let (left, right) = match s.rare.skip_spaces {
            SkipSpaces::Edges(start, end) => if s.rtl { (end, start) } else { (start, end) },
            // Odstępy między słowami omija dopiero malowanie.
            SkipSpaces::All => (true, true),
        };
        if !(left || right) || !frags.iter().filter(mine).any(|f| spaced(self.tree, f)) {
            return (text, text);
        }
        let ink = frags.iter().fold(NONE, |a, f| match f {
            Frag::Atomic(b) => join(a, (self.tree.boxes[*b].x, self.tree.boxes[*b].x + self.tree.boxes[*b].w)),
            _ => self.words(f).into_iter().fold(a, join),
        });
        (text, (if left { text.0.max(ink.0) } else { text.0 }, if right { text.1.min(ink.1) } else { text.1 }))
    }

    /// Długość, od której liczą się procenty: części elementu śródliniowego razem z `padding` albo sam tekst.
    fn length(&self, id: Id, (holder, line): Row, text: Span) -> f32 {
        let own = self.tree.boxes[holder].lines[line].frags.iter().filter_map(|f| match f {
            Frag::Box { owner, w, .. } if *owner == id => Some(*w),
            _ => None,
        });
        own.reduce(|a, b| a + b).unwrap_or(text.1 - text.0)
    }

    /// Pierwszy i ostatni wiersz z tekstem elementu oraz jego długość. Element śródliniowy rozcięty blokiem ma
    /// w każdym kawałku osobne końce.
    fn whole(&mut self, id: Id, holder: Id) -> (Row, Row, f32) {
        let inline = self.tree.boxes[id].kind == Kind::Inline;
        let top = if inline { holder } else { id };
        if let Some(w) = self.reaches.whole.get(&(id, top)) {
            return *w;
        }
        let mut rows = Vec::new();
        let mut stack = vec![top];
        while let Some(b) = stack.pop() {
            for line in 0..self.tree.boxes[b].lines.len() {
                let (_, text) = self.text_span(id, (b, line));
                if text.1 > text.0 {
                    rows.push(((b, line), self.length(id, (b, line), text)));
                }
            }
            stack.extend(self.tree.boxes[b].children.iter().rev().filter(|c| !inline && self.decorates(id, **c)));
        }
        let ends = |r: Option<&(Row, f32)>| r.map_or((holder, 0), |r| r.0);
        let whole = (ends(rows.first()), ends(rows.last()), rows.iter().map(|r| r.1).sum());
        self.reaches.whole.insert((id, top), whole);
        whole
    }

    pub(crate) fn reach(&mut self, id: Id, row: Row) -> Reach {
        if let Some(r) = self.reaches.known.get(&(id, row)) {
            return *r;
        }
        let (text, mut line) = self.text_span(id, row);
        let s = &self.tree.boxes[id].style;
        if s.rare.decoration_inset != Some((Len::ZERO, Len::ZERO)) {
            let (first, last, length) = if s.rare.decoration_clone { (row, row, self.length(id, row, line)) } else { self.whole(id, row.0) };
            // `auto` zostawia przerwę między sąsiednimi podkreśleniami.
            let (start, end) = s.rare.decoration_inset.as_ref().map_or((s.font_size / 12.0, s.font_size / 12.0), |i| (i.0.resolve(length), i.1.resolve(length)));
            let (start, end) = (if row == first { start } else { 0.0 }, if row == last { end } else { 0.0 });
            let (left, right) = if s.rtl { (end, start) } else { (start, end) };
            line = (line.0 + left, line.1 - right);
        }
        let r = Reach { text, line };
        self.reaches.known.insert((id, row), r);
        r
    }

    /// Odcinki linii elementu `id`, które rysuje ten kawałek tekstu, i zakres całej linii w wierszu.
    pub(crate) fn strokes(&mut self, id: Id, (holder, line, frag): (Id, usize, usize)) -> (Vec<Span>, Span) {
        let tree = self.tree;
        let f = &tree.boxes[holder].lines[line].frags[frag];
        let Frag::Text { x, w, .. } = f else { return Default::default() };
        let s = &tree.boxes[id].style;
        if let Some(own) = plain(tree, s, f) {
            return (vec![own], own);
        }
        let r = self.reach(id, (holder, line));
        let from = if *x <= r.text.0 { f32::NEG_INFINITY } else { *x };
        let to = if x + w >= r.text.1 { f32::INFINITY } else { x + w };
        let parts = if s.rare.skip_spaces == SkipSpaces::All { self.words(f) } else { vec![(from, to)] };
        (parts.into_iter().map(|p| (p.0.max(r.line.0), p.1.min(r.line.1))).filter(|p| p.1 > p.0).collect(), r.line)
    }
}
