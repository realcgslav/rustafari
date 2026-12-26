//! `white-space-trim`: white space that goes away next to a box or at its edges.

use crate::{
    block::Layout,
    tree::{Id, Kind, Tree, collapses},
};
use rf_css::style::WhiteSpace;
use rf_dom::FastMap;

impl Layout<'_> {
    /// What `white-space-trim` leaves of the texts of a container: from which byte to which. Empty on almost every page.
    pub(crate) fn spared(&self, id: Id) -> FastMap<Id, (usize, usize)> {
        let tree = &self.tree;
        let trim = |b: Id| tree.boxes[b].style.rare.space_trim;
        fn asked(tree: &Tree, b: Id) -> bool {
            tree.boxes[b].style.rare.space_trim != 0 || tree.boxes[b].kind == Kind::Inline && tree.boxes[b].children.iter().any(|&c| asked(tree, c))
        }
        let mut out = FastMap::default();
        if trim(id) == 0 && !tree.boxes[id].children.iter().any(|&c| asked(tree, c)) {
            return out;
        }
        /// What white space can be next to: a text, the start and the end of a box that lies in the line, or a thing that ends it.
        enum At {
            Text(Id),
            Start(Id),
            End(Id),
            Thing(Id),
        }
        let mut row = Vec::new();
        let mut stack: Vec<(Id, bool)> = tree.boxes[id].children.iter().rev().map(|&c| (c, false)).collect();
        while let Some((c, closing)) = stack.pop() {
            let b = &tree.boxes[c];
            match b.kind {
                _ if closing => row.push(At::End(c)),
                _ if tree.is_out_of_flow(c) || tree.is_float(c) => {}
                Kind::Text(_) => row.push(At::Text(c)),
                Kind::Inline => {
                    row.push(At::Start(c));
                    stack.push((c, true));
                    stack.extend(b.children.iter().rev().map(|&k| (k, false)));
                }
                _ => row.push(At::Thing(c)),
            }
        }
        let blank = |c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0C');
        let wide = |b: Id, start: bool| {
            let (border, padding, margin) = self.edges(b, 0.0);
            [border, padding, margin].iter().any(|e| if start { e.left } else { e.right } != 0.0)
        };
        // Takes white space away from `at` on, backwards or not, up to the first thing that isn't `ours`.
        let mut cut = |mut at: &mut dyn Iterator<Item = &At>, back: bool, inner: bool, last: Option<Id>| {
            // Segment breaks of a block: how much goes with the last one found.
            let mut found: Vec<(Id, usize, usize)> = Vec::new();
            let mut sure = 0;
            for a in &mut at {
                let t = match a {
                    At::Text(t) => *t,
                    At::Start(b) | At::End(b) if last == Some(*b) => break,
                    At::Start(b) if inner || !wide(*b, true) => continue,
                    At::End(b) if inner || !wide(*b, false) => continue,
                    _ => break,
                };
                let Kind::Text(src) = &tree.boxes[t].kind else { break };
                let ws = tree.boxes[t].style.white_space;
                let goes = |c: char| blank(c) && (inner || collapses(ws) || c != '\n' && ws == WhiteSpace::PreLine);
                let rest = if back { src.trim_end_matches(goes) } else { src.trim_start_matches(goes) };
                let gone = src.len() - rest.len();
                let block = inner && last.is_none();
                if block {
                    // Only up to the last segment break; what stands closer to the content stays.
                    let side = if back { &src[rest.len()..] } else { &src[..gone] };
                    if let Some(n) = if back { side.find('\n').map(|i| side.len() - i) } else { side.rfind('\n').map(|i| i + 1) } {
                        found.push((t, n, src.len()));
                        sure = found.len();
                    } else {
                        found.push((t, 0, src.len()));
                    }
                } else {
                    found.push((t, gone, src.len()));
                    sure = found.len();
                }
                if !rest.is_empty() {
                    break;
                }
            }
            for (i, &(t, n, len)) in found[..sure].iter().enumerate() {
                // Everything before a segment break further on goes away whole.
                let n = if i + 1 < sure { len } else { n };
                let e = out.entry(t).or_insert((0, len));
                if back { e.1 = e.1.min(len - n) } else { e.0 = e.0.max(n) }
            }
        };
        // `discard-inner` of the block itself.
        if trim(id) & 4 != 0 {
            cut(&mut row.iter(), false, true, None);
            cut(&mut row.iter().rev(), true, true, None);
        }
        for (i, a) in row.iter().enumerate() {
            let (b, sides) = match a {
                At::Start(b) => (*b, (true, false)),
                At::End(b) => (*b, (false, true)),
                At::Thing(b) if matches!(tree.boxes[*b].kind, Kind::Block | Kind::Lines) => (*b, (true, true)),
                _ => continue,
            };
            let t = trim(b);
            if sides.0 && t & 1 != 0 {
                cut(&mut row[..i].iter().rev(), true, false, None);
            }
            if sides.1 && t & 2 != 0 {
                cut(&mut row[i + 1..].iter(), false, false, None);
            }
            match a {
                At::Start(_) if t & 4 != 0 => cut(&mut row[i + 1..].iter(), false, true, Some(b)),
                At::End(_) if t & 4 != 0 => cut(&mut row[..i].iter().rev(), true, true, Some(b)),
                _ => {}
            }
        }
        out
    }
}
