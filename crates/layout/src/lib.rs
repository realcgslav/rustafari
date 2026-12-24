//! Układ strony: od DOM i stylów do pudełek z położeniem w pikselach CSS.

mod block;
mod columns;
mod flex;
mod fragment;
mod grid;
mod inline;
mod partial;
mod table;
mod tree;
mod turn;

pub use fragment::Piece;
pub use inline::{Frag, Line, font_units, spec, x_at};
pub use partial::{Change, Update, relayout, restyle};
pub use tree::{ACCENT, Box, Edges, Id, Kind, Natural, NaturalOf, Rule, Tree, Widget};
pub use turn::{Turn, grows_back};

use rf_css::{Cascade, State};
use rf_dom::Document;
use rf_text::Fonts;

/// Układa dokument w oknie o rozmiarze z `cascade.viewport`. `natural` podaje rozmiary obrazów.
pub fn layout(doc: &Document, cascade: &mut Cascade, state: &State, fonts: &Fonts, natural: NaturalOf) -> Option<Tree> {
    let viewport = cascade.viewport;
    let tree = tree::build(doc, cascade, state, natural)?;
    let mut l = block::Layout::new(tree, doc, fonts, viewport);
    let turn = l.turn_page();
    l.merge_borders(0);
    let root = l.tree.root;
    // W piśmie pionowym strona układa się w oknie z zamienionymi osiami.
    let viewport = if turn.swap { (viewport.1, viewport.0) } else { viewport };
    l.set_edges(root, viewport.0);
    let margin = l.tree.boxes[root].margin;
    let w = l.specified_width(root, viewport.0).unwrap_or(viewport.0 - margin.h());
    let w = l.clamp_width(root, w, viewport.0);
    l.layout_forced(root, viewport.0, Some(viewport.1), w, None);
    (l.tree.boxes[root].x, l.tree.boxes[root].y) = (margin.left, margin.top);
    l.finish(root, (0.0, 0.0), (0.0, 0.0, viewport.0, viewport.1), false);
    l.restore();
    Some(l.tree)
}
