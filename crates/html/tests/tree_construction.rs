//! Testy budowy drzewa z web-platform-tests (`tests/data`).

use rf_dom::{Document, NodeData, NodeId, Ns, Quirks};
use rf_html::Parser;
use std::{fmt::Write, fs, panic};

#[derive(Default, Debug)]
struct Case {
    data: String,
    context: Option<String>,
    scripting: Option<bool>,
    expected: String,
}

fn cases(src: &str) -> Vec<Case> {
    let mut out: Vec<Case> = Vec::new();
    let mut section = "";
    for line in src.split('\n') {
        match line {
            "#data" => {
                out.push(Case::default());
                section = line;
                continue;
            }
            "#description" => {
                section = line;
                continue;
            }
            "#script-on" => out.last_mut().unwrap().scripting = Some(true),
            "#script-off" => out.last_mut().unwrap().scripting = Some(false),
            _ => {}
        }
        if section != "#document" && matches!(line, "#errors" | "#new-errors" | "#document-fragment" | "#document")
            || line.starts_with("#script-o")
        {
            section = line;
            continue;
        }
        let Some(c) = out.last_mut() else { continue };
        match section {
            "#data" => c.data += &format!("{line}\n"),
            "#document-fragment" => c.context = Some(line.to_owned()),
            "#document" => c.expected += &format!("{line}\n"),
            _ => {}
        }
    }
    for c in &mut out {
        c.data.pop();
        c.expected = c.expected.trim_end_matches('\n').to_owned();
    }
    out
}

fn dump(d: &Document, n: NodeId, depth: usize, out: &mut String) {
    let pad = "  ".repeat(depth);
    for c in d.children(n) {
        let text = d.text(c).unwrap_or_default();
        match d.data(c) {
            NodeData::Document | NodeData::Fragment => unreachable!(),
            NodeData::Doctype(_) => writeln!(out, "| {pad}<!DOCTYPE {text}>").unwrap(),
            NodeData::Text(_) => writeln!(out, "| {pad}\"{text}\"").unwrap(),
            NodeData::Comment(_) => writeln!(out, "| {pad}<!-- {text} -->").unwrap(),
            NodeData::Pi(_) => writeln!(out, "| {pad}<?{text}?>").unwrap(),
            NodeData::Element { ns, name, .. } => {
                let prefix = match ns {
                    Ns::Html => "",
                    Ns::Svg => "svg ",
                    Ns::MathMl => "math ",
                };
                writeln!(out, "| {pad}<{prefix}{}>", d.names.str(name)).unwrap();
                let mut attrs: Vec<(String, &str)> = d
                    .attrs(c)
                    .map(|(k, v)| {
                        let k = d.names.str(k);
                        let known = matches!(
                            k,
                            "xlink:actuate" | "xlink:arcrole" | "xlink:href" | "xlink:role" | "xlink:show" | "xlink:title"
                                | "xlink:type" | "xml:lang" | "xml:space" | "xmlns:xlink"
                        );
                        (if ns != Ns::Html && known { k.replace(':', " ") } else { k.to_owned() }, v)
                    })
                    .collect();
                attrs.sort();
                for (k, v) in attrs {
                    writeln!(out, "| {pad}  {k}=\"{v}\"").unwrap();
                }
                let template = d.is_html(c, "template");
                if template {
                    writeln!(out, "| {pad}  content").unwrap();
                }
                dump(d, c, depth + 1 + template as usize, out);
            }
        }
    }
}

fn run(c: &Case, scripting: bool) -> String {
    let mut p = match &c.context {
        None => Parser::new(&c.data, scripting),
        Some(ctx) => {
            let (ns, tag) = match ctx.split_once(' ') {
                Some(("svg", t)) => (Ns::Svg, t),
                Some(("math", t)) => (Ns::MathMl, t),
                _ => (Ns::Html, ctx.as_str()),
            };
            Parser::fragment(&c.data, ns, tag, Quirks::No, scripting)
        }
    };
    while p.run().is_some() {}
    let root = if c.context.is_some() { p.doc.first_child(NodeId::ROOT).unwrap() } else { NodeId::ROOT };
    let mut out = String::new();
    dump(&p.doc, root, 0, &mut out);
    out.trim_end_matches('\n').to_owned()
}

/// Nazwa pliku i jego przypadki, w stałej kolejności.
fn all_cases() -> Vec<(String, Vec<Case>)> {
    let mut files: Vec<_> = fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data"))
        .unwrap()
        .map(|f| f.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "dat"))
        .collect();
    files.sort();
    files
        .iter()
        .map(|p| {
            let src = String::from_utf8_lossy(&fs::read(p).unwrap()).into_owned();
            (p.file_name().unwrap().to_string_lossy().into_owned(), cases(&src))
        })
        .collect()
}

/// Skleja losowe kawałki przypadków testowych. Parser nie może spanikować ani się zapętlić.
#[test]
fn odpornosc_na_uszkodzony_html() {
    let pool: Vec<Case> = all_cases().into_iter().flat_map(|f| f.1).collect();
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut rnd = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    for _ in 0..20_000 {
        let mut data = String::new();
        for _ in 0..1 + rnd(6) {
            let part: Vec<char> = pool[rnd(pool.len())].data.chars().take(400).collect();
            let (a, b) = (rnd(part.len() + 1), rnd(part.len() + 1));
            data.extend(&part[a.min(b)..a.max(b)]);
        }
        let context = pool[rnd(pool.len())].context.clone();
        let case = Case { data, context, ..Case::default() };
        if panic::catch_unwind(|| run(&case, true)).is_err() {
            panic!("panika dla ctx={:?}: {:?}", case.context, case.data);
        }
    }
}

#[test]
fn glebokie_zagniezdzenie_jest_ograniczone() {
    for tag in ["<div>", "<b>", "<svg>", "<table><td>"] {
        let doc = rf_html::parse(&tag.repeat(10_000));
        let depth = |n| std::iter::successors(Some(n), |&a| doc.parent(a)).count();
        let deepest = doc.descendants(NodeId::ROOT).step_by(97).map(depth).max().unwrap();
        assert!(deepest <= 600, "{tag}: głębokość {deepest}");
    }
}

#[test]
fn zgodnosc_z_wpt() {
    let (mut total, mut failed) = (0, 0);
    let mut report = String::new();
    for (name, cases) in all_cases() {
        // Te pliki sprawdzają wykonanie skryptu w trakcie parsowania, czego sam parser nie robi.
        if name.starts_with("scripted_") {
            continue;
        }
        for c in cases {
            for scripting in [false, true] {
                if c.scripting.is_some_and(|s| s != scripting) {
                    continue;
                }
                total += 1;
                let got = panic::catch_unwind(|| run(&c, scripting)).unwrap_or_else(|_| "PANIKA".into());
                if got != c.expected {
                    failed += 1;
                    if failed <= 12 {
                        let Case { data, context, expected, .. } = &c;
                        writeln!(report, "== {name} js={scripting} ctx={context:?}\n{data}\n-- oczekiwane\n{expected}\n-- jest\n{got}").unwrap();
                    }
                }
            }
        }
    }
    println!("{} z {total} poprawnych", total - failed);
    assert_eq!(failed, 0, "{failed} z {total} błędnych\n{report}");
}
