//! Układ strony: od DOM i stylów do pudełek z położeniem w pikselach CSS.

mod attach;
mod annotation;
pub mod bidi;
mod block;
mod breaks;
mod clamp;
mod columns;
mod contour;
mod flex;
mod fragment;
mod gaps;
pub mod grid;
mod inline;
mod letters;
mod partial;
mod quotes;
mod size;
mod table;
mod tree;
mod trim;
mod turn;

pub use attach::{Follow, ScrolledOf};
pub use annotation::Emphasized;
pub use fragment::Piece;
pub use block::symbol_size;
pub use contour::{OutlineOf, Outlined};
pub use inline::{Frag, Line, font_units, spec, backwards, clusters, x_at};
pub use partial::{Change, Update, relayout, restyle, swap};
pub use tree::{ACCENT, Box, Edges, Id, Kind, Mark, Marker, Natural, NaturalOf, Rule, Tree, Widget, collapses};
pub use turn::{Turn, grows_back, scrolls_back};

use rf_css::{Cascade, Container, Containers, State, style::ContainerType};
use rf_dom::Document;
use rf_text::Fonts;

/// Elementy, o których rozmiar pyta `@container`, i rozmiary ich treści.
pub fn containers(tree: &Tree) -> Containers {
    let boxes = tree.boxes.iter().filter(|b| b.style.rare.container_type != ContainerType::Normal);
    let size = |b: &Box| (b.w - b.border.h() - b.padding.h(), b.h - b.border.v() - b.padding.v());
    boxes.filter_map(|b| Some((b.node?, Container { size: size(b), style: b.style.clone() }))).collect()
}

/// Układa dokument w oknie o rozmiarze z `cascade.viewport`. `natural` podaje rozmiary obrazów, a `outline` kształty do omijania.
/// `scrolled` mówi, o ile przewinięto element albo (`None`) całą stronę. Zależy od tego położenie względem kotwic.
pub fn layout(doc: &Document, cascade: &mut Cascade, state: &State, fonts: &Fonts, natural: NaturalOf, outline: OutlineOf, scrolled: ScrolledOf) -> Option<Tree> {
    let viewport = cascade.viewport;
    let tree = tree::build(doc, cascade, state, natural)?;
    let mut l = block::Layout::new(tree, doc, fonts, outline, viewport);
    l.tree.viewport = viewport;
    l.scrolled = scrolled;
    let turn = l.turn_page();
    l.merge_borders(0);
    let root = l.tree.root;
    // W piśmie pionowym strona układa się w oknie z zamienionymi osiami.
    let viewport = if turn.swap { (viewport.1, viewport.0) } else { viewport };
    l.around = (viewport.0, Some(viewport.1), false);
    // Okno, do którego odnoszą się elementy bez pozycjonowanego przodka, ma kierunek pisma strony.
    l.from_end = l.tree.boxes[root].style.rtl;
    l.set_edges(root, viewport.0);
    let margin = l.tree.boxes[root].margin;
    let room = viewport.0 - margin.h();
    let w = match l.specified_width(root, viewport.0) {
        Some(w) => w,
        None if l.tree.boxes[root].kind == tree::Kind::Table => l.fit_content(root, room),
        None => room,
    };
    let w = l.clamp_width(root, w, viewport.0);
    l.layout_forced(root, viewport.0, Some(viewport.1), w, None);
    (l.tree.boxes[root].x, l.tree.boxes[root].y) = (margin.left, margin.top);
    l.finish_all(root, (0.0, 0.0), (0.0, 0.0, viewport.0, viewport.1));
    l.restore();
    Some(l.tree)
}
