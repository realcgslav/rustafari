//! Szukanie na stronie. Dopasowanie może przechodzić przez granice elementów śródliniowych, np. `<b>`.

use crate::{page::Page, text::text_of};
use rf_css::Color;
use rf_dom::NodeId;
use rf_layout::{Frag, Id, Kind, Tree};
use rf_render::Mark;
use rf_script::Fit;
use std::collections::HashSet;

const FOUND: Color = Color { r: 255, g: 214, b: 0, a: 150 };
const CURRENT: Color = Color { r: 255, g: 130, b: 0, a: 210 };

#[derive(Default)]
pub struct Find {
    query: Vec<char>,
    /// Dopasowania w kolejności strony, każde złożone z kawałków w kolejnych pudełkach tekstu.
    hits: Vec<Vec<Mark>>,
    at: usize,
    /// Where the current one starts. More of the page may come, also above it.
    start: Option<(NodeId, u32)>,
}

impl Find {
    pub fn hits(&self) -> &[Vec<Mark>] {
        &self.hits
    }

    pub fn marks(&self) -> impl Iterator<Item = Mark> + '_ {
        let color = |i: usize| if i == self.at { CURRENT } else { FOUND };
        self.hits.iter().enumerate().flat_map(move |(i, h)| h.iter().map(move |m| Mark { color: color(i), ..*m }))
    }
}

/// A character to compare, its text box and the bytes it takes there.
pub(crate) type Letter = (char, Id, usize, usize);

/// A character to compare: small letters, and a plain space for a hard one. Vowel signs of Hebrew and Arabic and lines that only
/// stretch a word don't count: a text may have them, and whoever searches doesn't type them.
pub(crate) fn fold(c: char) -> impl Iterator<Item = char> {
    let sign = c >= '\u{591}' && matches!(c, '\u{591}'..='\u{5BD}' | '\u{5BF}'..='\u{5C7}' | '\u{610}'..='\u{61A}' | '\u{640}' | '\u{64B}'..='\u{65F}' | '\u{670}' | '\u{6D6}'..='\u{6DC}' | '\u{6DF}'..='\u{6E8}' | '\u{6EA}'..='\u{6ED}');
    if c == '\u{A0}' { ' ' } else { c }.to_lowercase().filter(move |_| !sign)
}

impl Page {
    /// Szuka tekstu od miejsca, które widać. Zwraca numer bieżącego dopasowania i ich liczbę.
    pub fn find(&mut self, query: &str) -> (usize, usize) {
        self.find.start = None;
        self.find.query = query.chars().flat_map(fold).collect();
        if self.paper.is_some() {
            self.refind();
            let found = self.find_in_paper(self.find.query.iter().collect());
            self.remark();
            return found;
        }
        self.refind();
        let lines = self.view.iter().flat_map(|v| &v.0.boxes).flat_map(|b| &b.lines).filter(|l| l.y >= self.scroll.1);
        let below: HashSet<Id> = lines.flat_map(|l| &l.frags).filter_map(|f| if let Frag::Text { owner, .. } = f { Some(*owner) } else { None }).collect();
        self.find.at = self.find.hits.iter().position(|h| below.contains(&h[0].owner)).unwrap_or(0);
        self.find_step(0)
    }

    /// Przechodzi do następnego lub poprzedniego dopasowania, w kółko.
    pub fn find_step(&mut self, step: isize) -> (usize, usize) {
        if self.paper.is_some() {
            let found = self.step_in_paper(step);
            self.remark();
            return found;
        }
        let n = self.find.hits.len();
        if n == 0 {
            self.remark();
            return (0, 0);
        }
        self.find.at = (self.find.at as isize + step).rem_euclid(n as isize) as usize;
        self.bring_match(self.find.at);
        self.find.start = self.starts(self.find.hits[self.find.at][0]);
        self.remark();
        (self.find.at + 1, n)
    }

    pub(crate) fn bring_match(&mut self, i: usize) {
        let Some(start) = self.find.hits.get(i).map(|h| h[0]) else { return };
        if let Some((r, id)) = self.spot(start.owner, start.from) {
            let clip = self.view.as_ref().map_or(0, |v| v.1.clip_of_lines(&v.0, id));
            self.glide = None;
            self.bring(id, clip, r, [Fit::Near(0.0), Fit::Near(self.size.1 * 0.3)]);
        }
    }

    /// The number of the current match and how many there are, as the last layout has it.
    pub fn found(&self) -> (usize, usize) {
        if let Some(p) = &self.paper {
            return p.found();
        }
        let n = self.find.hits.len();
        ((self.find.at + 1).min(n), n)
    }

    fn starts(&self, m: Mark) -> Option<(NodeId, u32)> {
        Some((self.view.as_ref()?.0.boxes[m.owner].node?, m.from))
    }

    /// Ponawia szukanie, bo po przeliczeniu układu pudełka mają inne numery.
    pub(crate) fn refind(&mut self) {
        self.find.hits.clear();
        let (query, Some((tree, _))) = (&self.find.query, &self.view) else { return };
        if query.is_empty() {
            return;
        }
        let mut hits = Vec::new();
        for text in self.stretches(tree) {
            let mut i = 0;
            while i + query.len() <= text.len() {
                if !text[i..].iter().zip(query).all(|(t, q)| t.0 == *q) {
                    i += 1;
                    continue;
                }
                let mut parts: Vec<Mark> = Vec::new();
                for &(_, owner, from, to) in &text[i..i + query.len()] {
                    match parts.last_mut() {
                        Some(m) if m.owner == owner => m.to = to as u32,
                        _ => parts.push(Mark { owner, from: from as u32, to: to as u32, color: FOUND, ink: None, tall: true }),
                    }
                }
                hits.push(parts);
                i += query.len();
            }
        }
        let same = self.find.start.and_then(|s| hits.iter().position(|h| self.starts(h[0]) == Some(s)));
        self.find.at = same.unwrap_or(self.find.at).min(hits.len().saturating_sub(1));
        if let Some(p) = &self.paper {
            self.find.at = p.current().unwrap_or(usize::MAX);
        }
        self.find.hits = hits;
    }

    /// The text of the page, one container of lines after another.
    pub(crate) fn stretches(&self, tree: &Tree) -> Vec<Vec<Letter>> {
        let (mut out, mut container) = (Vec::<Vec<Letter>>::new(), None);
        let parents = tree.parents();
        for id in self.texts() {
            let mut block = parents[id];
            while tree.boxes[block].kind == Kind::Inline {
                block = parents[block];
            }
            if container.replace(block) != Some(block) {
                out.push(vec![]);
            }
            let letters = text_of(tree, id).char_indices().flat_map(|(i, c)| fold(c).map(move |f| (f, id, i, i + c.len_utf8())));
            out.last_mut().unwrap().extend(letters);
        }
        out
    }
}
