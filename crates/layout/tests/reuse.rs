//! A layout that takes over parts of the previous one must equal a layout done from nothing.

mod random;

use random::{Case, Sort, dump, elements};
use rf_dom::{Document, NodeId};
use rf_layout::difference;

/// Makes a failing round smaller: takes away elements and rules as long as the two layouts still differ.
fn shrink(seed: u64, round: usize, sort: Sort) -> Option<String> {
    #[derive(Clone, Copy)]
    enum Cut {
        Node(NodeId),
        Attr(NodeId, &'static str),
        Rule(NodeId, usize),
    }
    let make = |rounds: usize, cuts: &[Cut]| {
        let mut case = Case::new(seed, sort);
        (0..rounds).for_each(|_| case.step());
        for c in cuts {
            let (Cut::Node(n) | Cut::Attr(n, _) | Cut::Rule(n, _)) = *c;
            if !case.doc.descendants(NodeId::ROOT).any(|m| m == n) {
                continue;
            }
            match *c {
                Cut::Node(n) => case.doc.detach(n),
                Cut::Attr(n, a) => case.doc.set_attr(n, a, ""),
                Cut::Rule(n, i) => {
                    let rules: Vec<String> = case.doc.attr(n, "style").unwrap_or_default().split("; ").enumerate().filter(|r| r.0 != i).map(|r| r.1.to_owned()).collect();
                    case.doc.set_attr(n, "style", &rules.join("; "));
                }
            }
        }
        case
    };
    let fails = |cuts: &[Cut]| {
        let (a, mut b) = (make(round, cuts), make(round + 1, cuts));
        let mut around = Default::default();
        let old = a.look.layout(&a.doc, None, &mut around);
        let new = b.follow(old, &mut around);
        let fresh = b.look.layout(&b.doc, None, &mut around);
        let d = difference(&new?, &fresh?)?;
        let changes = b.changes.map(|c| (c.nodes, c.deep));
        Some(format!("{d}\nbefore ({}): {}\nafter ({}, {changes:?}): {}", a.look.size.0, dump(&a.doc, NodeId::ROOT), b.look.size.0, dump(&b.doc, NodeId::ROOT)))
    };
    let mut cuts = Vec::new();
    let mut best = fails(&cuts)?;
    loop {
        let (a, b) = (make(round, &cuts), make(round + 1, &cuts));
        let nodes = |d: &Document| d.descendants(NodeId::ROOT).filter(|&n| !["html", "head", "body"].iter().any(|t| d.is_html(n, t))).collect::<Vec<_>>();
        let mut tries: Vec<Cut> = nodes(&b.doc).into_iter().chain(nodes(&a.doc)).map(Cut::Node).collect();
        for n in elements(&b.doc) {
            tries.push(Cut::Attr(n, "class"));
            tries.extend((0..b.doc.attr(n, "style").unwrap_or_default().split("; ").count()).rev().map(|i| Cut::Rule(n, i)));
        }
        let before = best.len();
        for t in tries {
            cuts.push(t);
            match fails(&cuts) {
                Some(d) if d.len() < best.len() => best = d,
                _ => _ = cuts.pop(),
            }
        }
        if best.len() == before {
            return Some(best);
        }
    }
}

fn run(seeds: std::ops::Range<u64>, rounds: usize, sort: Sort) {
    let (mut boxes, mut laid, mut inside) = (0, 0, 0);
    // More of them for a longer search: `FROM=1000 SEEDS=5000`.
    let given = |name: &str| std::env::var(name).ok().and_then(|s| s.parse::<u64>().ok());
    let from = given("FROM").unwrap_or(seeds.start);
    for seed in from..given("SEEDS").map_or(seeds.end, |n| from + n) {
        let mut case = Case::new(seed, sort);
        let mut around = Default::default();
        let mut tree = case.look.layout(&case.doc, None, &mut around);
        for round in 0..rounds {
            case.step();
            tree = case.follow(tree.take(), &mut around);
            let fresh = case.look.layout(&case.doc, None, &mut around);
            let (Some(a), Some(b)) = (&tree, &fresh) else {
                assert!(tree.is_none() && fresh.is_none());
                continue;
            };
            (boxes, laid, inside) = (boxes + b.laid, laid + a.laid, inside + usize::from(!a.anew.is_empty()));
            if let Some(d) = difference(a, b) {
                panic!("seed {seed}, round {round}:\n{}", shrink(seed, round, sort).unwrap_or(d));
            }
        }
    }
    println!("{laid} of {boxes} laid out, {inside} changes stayed inside an element");
    assert!(sort != Sort::Closed || given("SEEDS").is_some() || inside > 50, "{inside}");
    assert!(sort != Sort::Usual || given("SEEDS").is_some() || laid * 2 < boxes, "{laid} of {boxes}");
}

#[test]
fn random_changes() {
    run(0..60, 40, Sort::Usual);
}

#[test]
fn vertical_text_and_ruby() {
    run(1000..1015, 30, Sort::Rare);
}

#[test]
fn changes_inside_elements() {
    run(2000..2060, 40, Sort::Closed);
}
