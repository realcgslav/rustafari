//! A display list brought up to date after a change that stayed inside an element must paint what a new one paints.

#[path = "../../layout/tests/random/mod.rs"]
mod random;

use random::{Case, FONTS, Look, Sort, dump};
use rf_dom::NodeId;
use rf_layout::{Changes, Tree};
use rf_render::{Frame, Glyphs, List, Rect, View, arrange, rearrange, render};

/// The number of a box and how far it can be scrolled.
type Area = (usize, Vec<f32>);

/// What the reader sees with the page scrolled by `y`, and how far each scrolled area goes.
fn look(list: &mut List, tree: &Tree, y: f32) -> (Vec<u32>, Vec<Area>) {
    let (w, h) = (400, 300);
    let window = Rect::new(0.0, y, w as f32, h as f32);
    let mut frame = Frame::new(w, h);
    FONTS.with(|fonts| {
        list.settle(&window);
        list.fill(tree, &window, fonts, &|_| None, &|_| None, &mut ());
        list.settle(&window);
        let view = View { decode: u64::MAX, scroll: (0.0, y), scale: 1.0, marks: &[], caret: None, inner: None, bars: [None; 2] };
        render(list, tree, fonts, &mut Glyphs::default(), view, &mut frame);
    });
    let mut areas: Vec<Area> = (0..list.clips.len()).filter_map(|i| if let rf_render::Motion::Scroll(s) = &list.clips[i].motion { Some((s.id, list.room(i).iter().flat_map(|r| [r.0, r.1]).collect())) } else { None }).collect();
    areas.sort_by(|a, b| a.partial_cmp(b).unwrap());
    areas.push((usize::MAX, vec![list.start.0, list.start.1, list.width, list.height]));
    (frame.px, areas)
}

/// The page takes its background from `<body>`, also from one that stands alone out of the flow.
#[test]
fn a_body_out_of_the_flow_gets_a_background() {
    for before in ["position: absolute", "position: absolute; contain: layout", "position: absolute; background: #ff0"] {
        let mut doc = rf_html::parse(&format!("<!doctype html><body style='{before}'><p>text"));
        let body = doc.descendants(NodeId::ROOT).find(|&n| doc.is_html(n, "body")).unwrap();
        let (look_at, mut around) = (Look { size: (400.0, 300.0), letters: false }, Default::default());
        let tree = look_at.layout(&doc, None, &mut around).unwrap();
        let mut list = arrange(&tree);
        doc.set_attr(body, "style", "position: absolute; background: #fcc");
        // Without something that needs a layout too it would be a change of colours alone.
        let p = doc.descendants(NodeId::ROOT).find(|&n| doc.is_html(n, "p")).unwrap();
        doc.set_attr(p, "style", "padding: 5px");
        let changes = Changes { nodes: [body, p].into_iter().collect(), looks: true, ..Changes::default() };
        let tree = look_at.layout(&doc, Some((tree, Some(&changes))), &mut around).unwrap();
        let light = tree.painted.as_ref().is_some_and(|p| FONTS.with(|f| list.recolor(&tree, f, p)));
        if !light || !tree.anew.is_empty() && list.mend(&tree, &tree.anew).is_none() {
            list = arrange(&tree);
        }
        assert!(look(&mut list, &tree, 0.0) == look(&mut arrange(&tree), &tree, 0.0), "{before}");
    }
}

/// Both lists must look the same and scroll as far. Places that have moved on together with others are rounded a little differently.
fn compare(old: &mut List, tree: &Tree, what: &dyn Fn() -> String) {
    let mut new = arrange(tree);
    for y in [0.0, 200.0] {
        let (a, b) = (look(old, tree, y), look(&mut new, tree, y));
        let near = a.1.len() == b.1.len() && a.1.iter().zip(&b.1).all(|(a, b)| a.0 == b.0 && a.1.iter().zip(&b.1).all(|(a, b)| (a - b).abs() < 0.01));
        assert!(near, "{:?}\n{:?}\n{}", a.1, b.1, what());
        let far = a.0.iter().zip(&b.0).position(|(a, b)| a != b);
        assert!(far.is_none(), "pixel {:?} at {y}, {}", far.map(|i| (i % 400, i / 400)), what());
    }
}

fn run(sort: Sort, seeds: u64) -> (usize, usize) {
    let given = |name: &str| std::env::var(name).ok().and_then(|s| s.parse::<u64>().ok());
    let from = given("FROM").unwrap_or(0);
    let (mut mended, mut asked, mut looked, mut boxes) = (0, 0, 0, 0);
    for seed in from..from + given("SEEDS").unwrap_or(seeds) {
        let mut case = Case::new(seed, sort);
        let mut around = Default::default();
        let mut tree = case.look.layout(&case.doc, None, &mut around);
        let mut list = tree.as_ref().map(arrange);
        tree.iter_mut().for_each(Tree::planned);
        for round in 0..40 {
            case.step();
            tree = case.follow(tree.take(), &mut around);
            let Some(t) = &mut tree else { continue };
            // As the page does it.
            let light = t.painted.as_ref().is_some_and(|p| list.as_mut().is_some_and(|l| FONTS.with(|f| l.recolor(t, f, p))));
            asked += usize::from(light && !t.anew.is_empty());
            if light && (t.anew.is_empty() || list.as_mut().is_some_and(|l| l.mend(t, &t.anew).is_some())) {
                mended += usize::from(!t.anew.is_empty());
            } else {
                let new = rearrange(t, list.take());
                (looked, boxes) = (looked + new.looked, boxes + t.boxes.len());
                list = Some(new);
            }
            t.planned();
            compare(list.as_mut().unwrap(), t, &|| format!("seed {seed}, round {round}, {:?}: {}", t.anew, dump(&case.doc, NodeId::ROOT)));
        }
    }
    println!("{mended} of {asked} lists brought up to date, new ones looked at {looked} of {boxes} boxes");
    (mended, boxes - looked)
}

#[test]
fn random_changes_inside_elements() {
    assert!(run(Sort::Closed, 60).0 > 0);
}

#[test]
fn random_changes() {
    run(Sort::Usual, 60);
    run(Sort::Rare, 15);
}

/// A new plan passes by what the layout has left alone or only moved.
#[test]
fn a_plan_looks_only_at_what_has_changed() {
    passes_by("", "");
    // Lists of sources are in columns, but nothing in them has moved to another one.
    passes_by("columns: 2", "break-inside: avoid");
}

fn passes_by(outer: &str, item: &str) {
    let text = "<p>a <b>b</b> c <i>d</i> e <a>f</a> g <b>h</b> i <u>j</u></p>".repeat(3);
    let mut doc = rf_html::parse(&format!("<!doctype html><body><p id=x>one</p><div style='{outer}'>{}</div><div style='position:relative'>two</div>", format!("<section style='{item}'>{text}</section>").repeat(50)));
    let x = doc.descendants(NodeId::ROOT).find(|&n| doc.attr(n, "id") == Some("x")).unwrap();
    let (look_at, mut around) = (Look { size: (400.0, 300.0), letters: false }, Default::default());
    let mut tree = look_at.layout(&doc, None, &mut around).unwrap();
    let list = arrange(&tree);
    assert!(list.looked > 1500);
    tree.planned();
    doc.set_attr(x, "style", "padding: 9px");
    let changes = Changes { nodes: [x].into_iter().collect(), looks: true, ..Changes::default() };
    let tree = look_at.layout(&doc, Some((tree, Some(&changes))), &mut around).unwrap();
    let mut new = rearrange(&tree, Some(list));
    assert!(new.looked < 20, "{} with {outer}", new.looked);
    compare(&mut new, &tree, &String::new);
}
