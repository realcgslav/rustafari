//! A display list brought up to date after a change that stayed inside an element must paint what a new one paints.

#[path = "../../layout/tests/random/mod.rs"]
mod random;

use random::{Case, FONTS, Sort, dump};
use rf_dom::NodeId;
use rf_layout::Tree;
use rf_render::{Frame, Glyphs, List, Rect, View, arrange, render};

/// What the reader sees with the page scrolled by `y`, and how far each scrolled area goes.
fn look(list: &mut List, tree: &Tree, y: f32) -> (Vec<u32>, Vec<String>) {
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
    let mut areas: Vec<String> = (0..list.clips.len()).filter_map(|i| if let rf_render::Motion::Scroll(s) = &list.clips[i].motion { Some(format!("{} {:?}", s.id, list.room(i))) } else { None }).collect();
    areas.sort();
    areas.push(format!("{:?} {} {}", list.start, list.width, list.height));
    (frame.px, areas)
}

#[test]
fn random_changes_inside_elements() {
    let given = |name: &str| std::env::var(name).ok().and_then(|s| s.parse::<u64>().ok());
    let from = given("FROM").unwrap_or(0);
    let (mut mended, mut asked) = (0, 0);
    for seed in from..from + given("SEEDS").unwrap_or(60) {
        let mut case = Case::new(seed, Sort::Closed);
        let mut around = Default::default();
        let mut tree = case.look.layout(&case.doc, None, &mut around);
        let mut list = tree.as_ref().map(arrange);
        for round in 0..40 {
            case.step();
            tree = case.follow(tree.take(), &mut around);
            let Some(t) = &tree else { continue };
            // As the page does it.
            let light = t.painted.as_ref().is_some_and(|p| list.as_mut().is_some_and(|l| FONTS.with(|f| l.recolor(t, f, p))));
            asked += usize::from(light && !t.anew.is_empty());
            if light && !t.anew.is_empty() && list.as_mut().is_some_and(|l| l.mend(t, &t.anew).is_some()) {
                mended += 1;
                let (old, mut new) = (list.as_mut().unwrap(), arrange(t));
                for y in [0.0, 200.0] {
                    let (a, b) = (look(old, t, y), look(&mut new, t, y));
                    assert_eq!(a.1, b.1, "seed {seed}, round {round}, {:?}: {}", t.anew, dump(&case.doc, NodeId::ROOT));
                    let far = a.0.iter().zip(&b.0).position(|(a, b)| a != b);
                    assert!(far.is_none(), "seed {seed}, round {round}, {:?}, pixel {:?} at {y}: {}", t.anew, far.map(|i| (i % 400, i / 400)), dump(&case.doc, NodeId::ROOT));
                }
            } else if !light || !t.anew.is_empty() {
                list = Some(arrange(t));
            }
        }
    }
    println!("{mended} of {asked} lists brought up to date");
    assert!(mended > 0);
}
