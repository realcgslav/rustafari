//! Thousands of boxes in each other must not stop the browser: the work grows with the depth, not with its square.

use rf_css::{Cascade, Sheet, State};
use rf_dom::NodeId;
use rf_layout::{Natural, layout};
use rf_text::Fonts;
use std::rc::Rc;

/// Looks at boxes for their margins and layouts of boxes, for `depth` copies of `open` in each other.
fn work(css: &str, open: &str, inside: &str, depth: usize) -> usize {
    let doc = rf_html::parse(&format!("<!doctype html><body>{}{inside}", open.repeat(depth)));
    let mut cascade = Cascade::new(vec![Rc::new(Sheet::parse(css.to_string()))], (800.0, 600.0), doc.quirks);
    let natural = |_: NodeId, _: Option<&str>| None::<Natural>;
    let tree = layout(&doc, &mut cascade, &State::default(), &Fonts::system(), &natural, &|_, _, _| None, &|_| (0.0, 0.0), None).unwrap();
    assert!(tree.boxes.len() > depth);
    tree.margins + tree.laid
}

#[test]
fn work_grows_with_the_depth() {
    // The parser and the style go down by calls too, so this needs more stack than a test gets.
    std::thread::Builder::new().stack_size(256 << 20).spawn(|| {
        for (css, open, inside) in [
            ("", "<div>", "a"),
            ("", "<div>", ""),
            ("", "<div><p></p>", ""),
            ("", "<div>a", ""),
            ("div { margin: 1% 0; padding: 0 1px }", "<div>", "a"),
            ("div { margin: 1px; width: 90%; border-left: 1px solid }", "<div>", ""),
            ("div { margin: 1% 0; min-width: 300px }", "<div>", "a"),
            ("p { float: left; width: 9px; height: 9px } div { margin-top: 1px }", "<div><p></p>", "a"),
            ("body { columns: 2 }", "<div>", "a"),
        ] {
            let (one, two) = (work(css, open, inside, 200), work(css, open, inside, 400));
            println!("{one} {two} {css} {open}{inside}");
            assert!(two < one * 5 / 2, "{one}, then {two}: {css} {open}{inside}");
        }
    }).unwrap().join().unwrap();
}
