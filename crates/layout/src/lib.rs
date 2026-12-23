//! Układ strony: od DOM i stylów do pudełek z położeniem w pikselach CSS.

mod block;
mod flex;
mod grid;
mod inline;
mod table;
mod tree;

pub use inline::{Frag, Line, spec};
pub use tree::{Box, Edges, Id, Kind, Natural, NaturalOf, Rule, Tree};

use rf_css::{Cascade, State};
use rf_dom::{Document, NodeId};
use rf_text::Fonts;

/// Układa dokument w oknie o rozmiarze z `cascade.viewport`. `natural` podaje rozmiary obrazów.
pub fn layout(doc: &Document, cascade: &mut Cascade, state: &State, fonts: &Fonts, natural: NaturalOf) -> Option<Tree> {
    let viewport = cascade.viewport;
    let tree = tree::build(doc, cascade, state, natural)?;
    let buttons = doc
        .descendants(NodeId::ROOT)
        .filter(|&n| doc.is_html(n, "button") || doc.is_html(n, "input") && matches!(doc.attr(n, "type"), Some("submit" | "button" | "reset")))
        .collect();
    let mut l = block::Layout { tree, fonts, viewport, pieces: Default::default(), buttons, anchors: Default::default(), merged: Default::default(), rules: Default::default() };
    l.merge_borders();
    let root = l.tree.root;
    l.set_edges(root, viewport.0);
    let margin = l.tree.boxes[root].margin;
    let w = l.specified_width(root, viewport.0).unwrap_or(viewport.0 - margin.h());
    let w = l.clamp_width(root, w, viewport.0);
    l.layout_forced(root, viewport.0, Some(viewport.1), w, None);
    (l.tree.boxes[root].x, l.tree.boxes[root].y) = (margin.left, margin.top);
    l.finish(root, (0.0, 0.0), (0.0, 0.0, viewport.0, viewport.1), false);
    Some(l.tree)
}
