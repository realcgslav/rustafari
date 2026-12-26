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
mod local;
mod partial;
mod quotes;
mod reuse;
mod size;
mod table;
mod tint;
mod tree;
mod spaces;
mod trim;
mod turn;

pub use attach::{Follow, ScrolledOf};
pub use annotation::Emphasized;
pub use fragment::Piece;
pub use block::symbol_size;
pub use contour::{OutlineOf, Outlined};
pub use inline::{Frag, Line, font_units, spec, backwards, clusters, stretch, x_at};
pub use partial::{Moving, swap};
pub use tree::{ACCENT, Box, Changes, Edges, Id, Kind, Mark, Marker, Natural, NaturalOf, Rule, Tree, Widget, accent, collapses};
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

/// The first difference between two layouts of the same document. Tests use it to compare a layout that took over
/// parts of an older one with a layout done from nothing.
pub fn difference(a: &Tree, b: &Tree) -> Option<String> {
    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() <= 0.03 + a.abs() * 1e-6
    }
    // A box placed next to an anchor has its edges in the style.
    fn similar(a: &rf_css::Style, b: &rf_css::Style) -> bool {
        let sides = |s: &rf_css::Style| [&s.top, &s.right, &s.bottom, &s.left].map(|z| if let rf_css::style::Size::Len(l) = z { l.resolve(0.0) } else { 0.0 });
        let same = rf_css::Style { top: b.top.clone(), right: b.right.clone(), bottom: b.bottom.clone(), left: b.left.clone(), ..a.clone() };
        same == *b && sides(a).iter().zip(sides(b)).all(|(a, b)| near(*a, b))
    }
    fn walk(a: &Tree, b: &Tree, i: Id, j: Id, path: &mut Vec<String>) -> Option<String> {
        let (x, y) = (&a.boxes[i], &b.boxes[j]);
        path.push(format!("{:?} {:?}", x.node, x.kind));
        let all = |l: &[f32], r: &[f32]| l.len() == r.len() && l.iter().zip(r).all(|(l, r)| near(*l, *r));
        let area = |b: &Box| [b.x, b.y, b.w, b.h, b.border.h(), b.border.v(), b.padding.h(), b.padding.v()];
        // Boxes of texts and of elements inside a line have no place of their own.
        let placed = !matches!(x.kind, Kind::Text(_) | Kind::Break | Kind::Inline);
        // What stands in lines that were cut off has no place, and nobody sees it.
        if placed && !y.placed {
            path.pop();
            return None;
        }
        let own = match () {
            _ if (x.node, &x.kind, x.children.len(), x.widget, x.clamped, x.merged) != (y.node, &y.kind, y.children.len(), y.widget, y.clamped, y.merged) => Some(format!("{:?}\n{:?}", (x.children.len(), x.widget, x.clamped, x.merged), (y.children.len(), y.widget, y.clamped, y.merged))),
            _ if x.style != y.style && !similar(&x.style, &y.style) => Some("style".into()),
            _ if placed && !all(&area(x), &area(y)) => Some(format!("{:?}\n{:?}", area(x), area(y))),
            _ if placed && x.marker.is_some() && x.kind != Kind::Replaced && (&x.marker != &y.marker || x.marker.as_ref().zip(y.marker.as_ref()).is_some_and(|(x, y)| !near(x.shift, y.shift))) => Some(format!("{:?}\n{:?}", x.marker, y.marker)),
            _ if x.lines.len() != y.lines.len() => Some(format!("{:?}\n{:?}", x.lines, y.lines)),
            _ => None,
        };
        let frag = |f: &Frag| match f {
            Frag::Text { x, y, w, runs, .. } => vec![*x, *y, *w, runs.len() as f32],
            Frag::Box { x, y, w, h, first, last, .. } => vec![*x, *y, *w, *h, f32::from(*first), f32::from(*last)],
            Frag::Atomic(_) => vec![],
        };
        let own = own.or_else(|| {
            x.lines.iter().zip(&y.lines).find_map(|(l, m)| {
                let same = all(&[l.y, l.h, l.base], &[m.y, m.h, m.base]) && l.frags.len() == m.frags.len() && l.frags.iter().zip(&m.frags).all(|(f, g)| all(&frag(f), &frag(g)));
                (!same).then(|| format!("{l:?} {:?}\n{m:?} {:?}", l.frags.iter().map(frag).collect::<Vec<_>>(), m.frags.iter().map(frag).collect::<Vec<_>>()))
            })
        });
        let pieces = |t: &Tree, i: Id| t.pieces.get(&i).into_iter().flatten().flat_map(|p| [p.x, p.y, p.w, p.h, p.skip.0, p.skip.1, p.lines.0 as f32, p.lines.1 as f32]).collect::<Vec<f32>>();
        let rules = |t: &Tree, i: Id| t.rules.get(&i).into_iter().flatten().flat_map(|r| [r.x, r.y, r.w, r.h, f32::from(r.color.r), f32::from(r.color.g), f32::from(r.color.b), f32::from(r.color.a)]).collect::<Vec<f32>>();
        let own = own.or_else(|| (!all(&pieces(a, i), &pieces(b, j))).then(|| format!("pieces {:?}\n{:?}", pieces(a, i), pieces(b, j))));
        let own = own.or_else(|| (!all(&rules(a, i), &rules(b, j))).then(|| format!("rules {:?}\n{:?}", rules(a, i), rules(b, j))));
        let noted = |t: &Tree, i: Id| [t.ports.contains_key(&i), t.grids.contains_key(&i), t.trimmed.contains_key(&i), t.unseen.contains(&i), t.followers.contains_key(&i)];
        let own = own.or_else(|| (noted(a, i) != noted(b, j)).then(|| format!("port, grid, trimmed, unseen, follower {:?}\n{:?}", noted(a, i), noted(b, j))));
        // The innermost difference explains the ones around it.
        let inner = x.children.iter().zip(&y.children).find_map(|(&i, &j)| walk(a, b, i, j, path));
        let out = inner.or_else(|| own.map(|o| format!("{}\n{o}", path.join(" > "))));
        path.pop();
        out
    }
    walk(a, b, a.root, b.root, &mut Vec::new())
}

/// The layout before this one.
#[derive(Default)]
pub struct Old<'a> {
    pub tree: Tree,
    /// What has changed since then. `None` when it could be anything.
    pub changes: Option<&'a Changes>,
    /// Whether nothing of it holds, because letters have other sizes now. It can still be shown.
    pub void: bool,
    /// See `Rest`.
    pub rest: Option<Rest<'a>>,
}

/// Called every millisecond or two while the boxes are being built, the longest part of a layout. The old ones still lie in their
/// places then, untouched, so whoever kept the old picture can go on showing it.
pub type Rest<'a> = &'a mut dyn FnMut(&mut Tree);

/// What a layout works from.
pub(crate) struct Ask<'a> {
    pub doc: &'a Document,
    pub cascade: &'a mut Cascade,
    pub state: &'a State,
    pub fonts: &'a Fonts,
    pub natural: NaturalOf<'a>,
    pub outline: OutlineOf<'a>,
    pub scrolled: ScrolledOf<'a>,
}

/// Lays the document out in a window of the size `cascade.viewport`. `natural` gives the sizes of pictures and `outline` the shapes
/// to flow around. `scrolled` tells how far an element, or the whole page (`None`), is scrolled, which moves what stands next to anchors.
///
/// Whatever is equal in the `old` tree keeps its boxes and finished layout, so the result is the same as without it, only sooner.
/// With the changes since then even the boxes of the rest are not built. When just the look of some boxes changed, `Tree::painted` lists them.
pub fn layout(doc: &Document, cascade: &mut Cascade, state: &State, fonts: &Fonts, natural: NaturalOf, outline: OutlineOf, scrolled: ScrolledOf, old: Option<Old>) -> Option<Tree> {
    layout_start(doc, cascade, state, fonts, natural, outline, scrolled, old, usize::MAX)
}

/// [`layout`] of only the first `most` elements, as if the rest of the document were still on its way.
#[allow(clippy::too_many_arguments)]
pub fn layout_start(doc: &Document, cascade: &mut Cascade, state: &State, fonts: &Fonts, natural: NaturalOf, outline: OutlineOf, scrolled: ScrolledOf, old: Option<Old>, most: usize) -> Option<Tree> {
    let viewport = cascade.viewport;
    // In text written downwards the layout rebuilds the tree, and first lines have styles of their own.
    let joins = |t: &Tree| !t.vertical && t.leads.is_empty();
    let Old { mut tree, mut changes, void, rest } = old.unwrap_or_default();
    if let Some(c) = changes.filter(|c| c.looks && !void && !joins(&tree) && tree.viewport == viewport && tree.given.is_empty())
        && tint::tint(&mut tree, doc, cascade, state, c)
    {
        return Some(tree);
    }
    tree.anew.clear();
    let mut ask = Ask { doc, cascade, state, fonts, natural, outline, scrolled };
    if let Some(c) = changes.filter(|_| !void && joins(&tree) && tree.viewport == viewport)
        && local::patch(&mut tree, &mut ask, c)
    {
        return Some(tree);
    }
    let mut aside = None;
    if void || !joins(&tree) || changes.is_none() && tree.annotated {
        (aside, changes) = (Some(std::mem::take(&mut tree)), None);
    }
    let (was, start, before) = (tree.root, tree.boxes.len(), tree.viewport);
    let anchored = !tree.given.is_empty();
    for (id, style) in tree.given.drain() {
        tree.boxes[id].style = style;
    }
    tree::build(&mut tree, doc, cascade, state, natural, changes, most, rest, &mut aside)?;
    drop(aside);
    let anew = |cascade: &mut Cascade| layout_start(doc, cascade, state, fonts, natural, outline, scrolled, None, most);
    if start > 0 && !joins(&tree) {
        return anew(cascade);
    }
    let mut l = block::Layout::new(tree, doc, fonts, outline, viewport);
    l.keep_line_heights(start);
    if start > 0 {
        let (origins, painted) = reuse::join(&mut l.tree, was, start, changes);
        l.tree.laid = 0;
        l.tree.painted = painted.filter(|_| changes.is_some() && before == viewport && !anchored);
        if l.tree.painted.is_some() {
            return Some(l.tree);
        }
        l.origins = reuse::tidy(&mut l.tree, origins);
        if l.tree.annotated {
            // Notes above lines reach too far for parts of the page to stay.
            return anew(cascade);
        }
        l.tree.followers.clear();
        l.tree.unseen.clear();
    }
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
    l.finish_all(root, (0.0, 0.0), (0.0, 0.0, viewport.0, viewport.1), false);
    l.restore();
    l.tree.margins = l.struts.get_mut().steps.get();
    l.settle_left();
    Some(l.tree)
}
