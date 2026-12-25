//! Which elements could match other rules after a change of the document.
//!
//! Browsers usually answer this from the names in selectors: a rule that ends with `.b` may concern everything with that class.
//! A selector that ends with `:not([hidden])` then concerns the whole page, and one element added to `<body>` styles it all again.
//! Here the whole selector is matched against the document as it is now, in three values. Only what really changed is
//! uncertain, together with what this module doesn't follow. A selector whose result is a certain "no" was "no" before as well.

use crate::selector::{Ancestors, Comb, Selector, Simple, State, parent_element, prev_element};
use rf_dom::{Document, FastMap, NodeId};
use std::collections::HashSet;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Sure {
    No,
    Maybe,
    Yes,
}

/// What a part of a selector is matched against.
#[derive(Clone, Copy)]
enum Place {
    Node(NodeId),
    /// Any child that this element has now or had before.
    Child(NodeId),
}

#[derive(Default)]
pub(crate) struct Doubt {
    /// Identifiers, classes and attributes that changed. The kinds are those of `cascade::Word`.
    names: FastMap<NodeId, Vec<(u8, Box<str>)>>,
    /// Elements whose list of children changed.
    parents: HashSet<NodeId>,
}

impl Doubt {
    pub fn name(&mut self, n: NodeId, kind: u8, name: &str) {
        self.names.entry(n).or_default().push((kind, name.into()));
    }

    pub fn children(&mut self, n: NodeId) {
        self.parents.insert(n);
    }

    /// The start of a filter of ancestors that also lets through the names they had before.
    pub fn filter(&self) -> Ancestors {
        self.names.values().flatten().fold(Ancestors::default(), |f, (kind, name)| f.with_name(*kind, name))
    }

    /// Whether the selector may match `n` now or could have before the changes.
    pub fn may_match(&self, s: &Selector, doc: &Document, n: NodeId) -> bool {
        self.from(s, 0, doc, Place::Node(n)) != Sure::No
    }

    fn from(&self, s: &Selector, i: usize, doc: &Document, at: Place) -> Sure {
        let part = &s.parts[i];
        let own = match at {
            Place::Child(_) => if part.simples.iter().any(|s| matches!(s, Simple::Never)) { Sure::No } else { Sure::Maybe },
            // Counting siblings is the slowest, so it goes last.
            Place::Node(n) => {
                let all = |nth: bool| part.simples.iter().filter(|s| matches!(s, Simple::Nth { .. }) == nth).map(|s| self.one(s, doc, n)).min().unwrap_or(Sure::Yes);
                match all(false) {
                    Sure::No => Sure::No,
                    sure => sure.min(all(true)),
                }
            }
        };
        if own == Sure::No || i + 1 == s.parts.len() {
            return own;
        }
        if matches!(part.comb, Comb::Slot | Comb::Host) || s.parts[i + 1].simples.iter().any(|s| s.is_host(false)) {
            return Sure::Maybe;
        }
        let rest = |at| self.from(s, i + 1, doc, at);
        let up = match at {
            Place::Node(n) => parent_element(doc, n),
            Place::Child(p) => doc.element_name(p).map(|_| p),
        };
        let over = |it: &mut dyn Iterator<Item = NodeId>| {
            let mut best = Sure::No;
            for n in it {
                best = best.max(rest(Place::Node(n)));
                if best == Sure::Yes {
                    break;
                }
            }
            best
        };
        own.min(match (part.comb, at) {
            (Comb::Child, _) => over(&mut up.into_iter()),
            (Comb::Descendant, _) => over(&mut std::iter::successors(up, |&p| parent_element(doc, p))),
            (_, Place::Child(_)) => rest(at),
            (_, Place::Node(n)) => match doc.parent(n).filter(|p| self.stirred(*p)) {
                Some(p) => rest(Place::Child(p)),
                None if part.comb == Comb::Next => over(&mut prev_element(doc, n).into_iter()),
                None => over(&mut std::iter::successors(prev_element(doc, n), |&p| prev_element(doc, p))),
            },
        })
    }

    /// Whether the children of `n` may have been in other places.
    fn stirred(&self, n: NodeId) -> bool {
        self.parents.contains(&n) || self.parents.contains(&NodeId::ROOT)
    }

    fn one(&self, s: &Simple, doc: &Document, n: NodeId) -> Sure {
        let best = |l: &[Selector]| l.iter().filter(|s| s.pseudo.is_none()).map(|s| self.from(s, 0, doc, Place::Node(n))).max().unwrap_or(Sure::No);
        let changed = |kind: u8, name: &str| self.names.get(&n).is_some_and(|l| l.iter().any(|w| w.0 == kind && w.1.eq_ignore_ascii_case(name)));
        let doubtful = match s {
            Simple::Not(l) => {
                return match best(l) {
                    Sure::No => Sure::Yes,
                    Sure::Maybe => Sure::Maybe,
                    Sure::Yes => Sure::No,
                };
            }
            Simple::Is(l) if !l.is_empty() => return best(l),
            Simple::Id(v) => changed(0, v),
            Simple::Class(v) => changed(1, v),
            Simple::Attr { name, .. } => changed(2, name),
            Simple::Link => changed(2, "href"),
            Simple::Nth { of, .. } => of.is_some() || doc.parent(n).is_some_and(|p| self.stirred(p)),
            Simple::Is(_) | Simple::Tag(_) | Simple::Root | Simple::Never => false,
            // State, `:has()`, `:empty`, languages and components are watched elsewhere.
            _ => true,
        };
        match doubtful {
            true => Sure::Maybe,
            false if s.matches(doc, n, &State::default()) => Sure::Yes,
            false => Sure::No,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::selector::parse_list;

    #[test]
    fn only_what_changed_is_uncertain() {
        let mut d = rf_html::parse("<div id=a class=k><p id=b class=x></p><p id=c></p></div><section id=d><p id=e></p><p id=f></p></section>");
        let ids = ["a", "b", "c", "d", "e", "f"].map(|i| (i, d.by_id(i).unwrap()));
        let id = |i: &str| ids.iter().find(|p| p.0 == i).unwrap().1;
        let mut now = Doubt::default();
        now.children(id("d"));
        now.name(id("a"), 1, "gone");
        let may = |sel: &str, n: &str| now.may_match(&parse_list(sel, None).unwrap()[0], &d, id(n));
        // The siblings of `f` may have been different, but not what lies above it.
        for (sel, n, want) in [
            (":not([hidden]) ~ :not([hidden])", "f", true),
            (".space > :not([hidden]) ~ :not([hidden])", "f", false),
            ("section > .lost + p", "e", true),
            ("section > .lost + b", "e", false),
            ("div > .lost + p", "e", false),
            (".lost > .lost + p", "e", false),
            ("p:nth-child(7)", "e", true),
            ("p:nth-child(7)", "c", false),
            // The changed class counts as both present and missing.
            (".gone > p", "b", true),
            (".gone > p", "e", false),
            ("div:not(.gone) p", "b", true),
            (":is(.gone, .other) .x", "b", true),
            (":is(.gone, .other) .x", "c", false),
            ("div:not(.k) p", "b", false),
            // The one that was before it can't have changed.
            (".x + p", "c", true),
            (".y + p", "c", false),
            (".y:hover + p", "c", false),
            (".x:hover + p", "c", true),
        ] {
            assert_eq!(may(sel, n), want, "{sel} {n}");
        }
        let seen = |sel: &str, n: &str| now.filter().with(&d, d.parent(id(n)).unwrap()).may_match(&parse_list(sel, None).unwrap()[0]);
        assert!(seen(".gone p", "b") && seen(".k p", "b") && !seen(".other p", "b"));
    }
}
