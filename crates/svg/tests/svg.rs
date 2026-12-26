//! Sceny z plików SVG, w tym złośliwych.

use rf_css::Color;
use rf_render::{Fill, Node, Rect, Scene, apply};
use rf_text::Fonts;
use std::{cell::RefCell, rc::Rc};

thread_local!(static FONTS: Rc<Fonts> = Rc::new(Fonts::system()));

fn image(source: &str, images: rf_svg::Images) -> Option<Scene> {
    rf_svg::image(source, None, &FONTS.with(Rc::clone), images)
}

fn draw(body: &str) -> Scene {
    let source = format!("<?xml version='1.0'?><svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 100 100'>{body}</svg>");
    image(&source, &|_| None).unwrap()
}

/// Ścieżki sceny po kolei: prostokąt na rysunku (w pełnych jednostkach) i kolor, a dla gradientu `None`.
fn paths(nodes: &[Node]) -> Vec<([i32; 4], Option<Color>)> {
    let mut out = vec![];
    for n in nodes {
        match n {
            Node::Path { path, matrix, fill, .. } => {
                let b = path.bounds(matrix).unwrap();
                let color = if let Fill::Color(c) = fill { Some(*c) } else { None };
                out.push(([b.x0, b.y0, b.w(), b.h()].map(|v| v.round() as i32), color));
            }
            Node::Group { nodes, .. } | Node::Filter { nodes, .. } => out.extend(paths(nodes)),
            Node::Image { .. } => {}
        }
    }
    out
}

fn boxes(body: &str) -> Vec<[i32; 4]> {
    paths(&draw(body).nodes).into_iter().map(|p| p.0).collect()
}

#[test]
fn rozmiar_naturalny() {
    let size = |attrs: &str| {
        let s = image(&format!("<svg {attrs}><path/></svg>"), &|_| None).unwrap();
        (s.natural.w, s.natural.h, s.natural.ratio)
    };
    assert_eq!(size("width='20' height='10px'"), (Some(20.0), Some(10.0), Some(2.0)));
    assert_eq!(size("viewBox='0 0 30 10'"), (None, None, Some(3.0)));
    assert_eq!(size("width='100%' height='5' viewBox='0,0,30,10'"), (None, Some(5.0), Some(3.0)));
    assert_eq!(size("viewBox='0 0 0 10'"), (None, None, None));
}

#[test]
fn ksztalty_i_przeksztalcenia() {
    assert_eq!(boxes("<rect x='1' y='2' width='30%' height='4'/><circle cx='50' cy='50' r='10'/>"), [[1, 2, 30, 4], [40, 40, 20, 20]]);
    assert_eq!(boxes("<g transform='translate(10 20) scale(2)'><rect width='5' height='5'/></g>"), [[10, 20, 10, 10]]);
    assert!(boxes("<rect width='-1' height='5'/><circle/><defs><rect width='5' height='5'/></defs>").is_empty());
    // Kaskada: atrybut przegrywa z regułą, a `currentColor` bierze kolor elementu.
    let s = draw("<style>.a{fill:#00f} :root > g{color:red}</style><rect class='a' fill='lime' width='1' height='1'/><g><rect fill='currentColor' width='1' height='1'/></g>");
    let rgb = |r, g, b| Some(Color { r, g, b, a: 255 });
    assert_eq!(paths(&s.nodes).iter().map(|p| p.1).collect::<Vec<_>>(), [rgb(0, 0, 255), rgb(255, 0, 0)]);
}

#[test]
fn uzycie_symbolu() {
    let symbol = "<symbol id='s' viewBox='0 0 10 10'><rect width='10' height='10'/></symbol>";
    assert_eq!(boxes(&format!("{symbol}<use href='#s' x='5' y='6' width='20' height='20'/>")), [[5, 6, 20, 20]]);
    // Proporcje zostają, a treść trafia na środek.
    assert_eq!(boxes(&format!("{symbol}<use xlink:href='#s' width='40' height='20'/>")), [[10, 0, 20, 20]]);
    assert_eq!(boxes("<rect id='r' width='3' height='3'/><use href='#r' x='7'/>"), [[0, 0, 3, 3], [7, 0, 3, 3]]);
}

#[test]
fn gradient_i_brakujace_odwolania() {
    let g = "<linearGradient id='g'><stop stop-color='red'/><stop offset='1'/></linearGradient><linearGradient id='h' href='#g' x2='.5'/>";
    let kinds = |fill: &str| paths(&draw(&format!("{g}<rect width='9' height='9' fill='{fill}'/>")).nodes).iter().map(|p| p.1.is_none()).collect::<Vec<_>>();
    assert_eq!(kinds("url(#g)"), [true]);
    assert_eq!(kinds("url(#h)"), [true]);
    assert_eq!(kinds("url(#x) red"), [false]);
    assert!(kinds("url(#x)").is_empty());
}

#[test]
fn przycinanie_i_maski() {
    let masks = |body: &str| match draw(body).nodes.as_slice() {
        [Node::Group { mask: Some((nodes, luminance)), .. }] => Some((paths(nodes).into_iter().map(|p| p.0).collect::<Vec<_>>(), *luminance)),
        _ => None,
    };
    let defs = "<clipPath id='c' clipPathUnits='objectBoundingBox'><rect width='.5' height='1'/></clipPath><mask id='m'><rect width='8' height='8' fill='#fff'/></mask><clipPath id='e'/>";
    let rect = |attr: &str| format!("{defs}<rect x='10' width='20' height='20' {attr}/>");
    assert_eq!(masks(&rect("clip-path='url(#c)'")), Some((vec![[10, 0, 10, 20]], false)));
    assert_eq!(masks(&rect("mask='url(#m)'")), Some((vec![[0, 0, 8, 8]], true)));
    assert_eq!(masks(&rect("clip-path='url(#e)'")), Some((vec![], false)));
    assert_eq!(masks(&rect("clip-path='url(#brak)'")), None);
}

#[test]
fn tekst() {
    let b = boxes("<text x='50' y='50' font-size='20' text-anchor='middle'>HHH</text>");
    let [x, y, w, h] = b[0];
    assert!((x + w / 2 - 50).abs() <= 1 && y + h == 50 && w > 30, "{b:?}");
    // Odstępy między elementami zwijają się do jednego.
    let end = |s: &str| boxes(s).last().map(|b| b[0] + b[2]);
    assert_eq!(end("<text font-size='20'>a <tspan> b</tspan></text>"), end("<text font-size='20'>\n a b\n</text>"));
}

#[test]
fn bez_sieci_i_skryptow() {
    let asked = RefCell::new(vec![]);
    let source = "<svg><style>@import 'http://a/x.css';</style><script>x</script><image href='http://a/b.png' width='5' height='5'/>\
        <image href='file:///etc/passwd' width='5' height='5'/><image href='data:image/png,x' width='5' height='5'/><use href='http://a/b.svg#c'/></svg>";
    let s = image(source, &|u| {
        asked.borrow_mut().push(u.to_owned());
        None
    });
    assert!(s.unwrap().nodes.is_empty());
    assert_eq!(asked.into_inner(), ["data:image/png,x"]);
}

#[test]
fn encje() {
    let s = image("<!DOCTYPE svg [<!ENTITY a \"fill:red\"><!ENTITY b \"&a;&a;\">]><svg><rect style='&a;' width='1' height='1'/><desc>&b;</desc></svg>", &|_| None);
    assert_eq!(paths(&s.unwrap().nodes)[0].1.unwrap().r, 255);
}

#[test]
fn zlosliwe_pliki() {
    // Cykl urywa się przy powtórzeniu: prostokąt z `a` rysuje samo `a`, `b` w `a` i `a` w `b`.
    assert_eq!(boxes("<g id='a'><use href='#b'/><rect width='9' height='9'/></g><g id='b'><use href='#a'/></g>").len(), 3);
    for body in [
        "<mask id='m'><rect width='9' height='9' mask='url(#m)'/></mask><rect width='9' height='9' mask='url(#m)'/>",
        "<clipPath id='c' clip-path='url(#c)'><rect width='9' height='9' clip-path='url(#c)'/></clipPath><rect width='9' height='9' clip-path='url(#c)'/>",
        "<pattern id='p' width='1e-9' height='1e-9' href='#p'><rect width='9' height='9' fill='url(#p)'/></pattern><rect width='9' height='9' fill='url(#p)'/>",
        "<linearGradient id='g' href='#g'/><rect width='9' height='9' fill='url(#g)'/>",
        "<marker id='k'><path d='M0 0L1 1' marker-end='url(#k)'/></marker><path d='M0 0L1 1' marker-end='url(#k)'/>",
        "<rect width='1e38' height='1e38' transform='scale(1e30)'/><path d='M1e38 0A1e-30 1e30 0 1 1 1e38 1e38' stroke='red' stroke-width='1e38'/>",
        "<text x='1e38 NaN' dx='ż'>ąę\u{0}</text><use/><use href='#'/><use href='#ż'/>",
    ] {
        draw(body);
    }
    // Dziesięć w dwunastej kopii zatrzymuje budżet, a 50 tysięcy poziomów limit zagnieżdżenia.
    let mut bomb = String::from("<defs><rect id='a0' width='9' height='9'/>");
    (1..12).for_each(|i| bomb += &format!("<g id='a{i}'>{}</g>", format!("<use href='#a{}'/>", i - 1).repeat(10)));
    assert!(boxes(&(bomb + "</defs><use href='#a11'/>")).len() < 500_000);
    assert!(boxes(&format!("{}<rect width='9' height='9'/>", "<g>".repeat(50_000))).is_empty());
}

#[test]
fn ucieta_tresc_nie_psuje_programu() {
    let source = include_str!("wzor.svg");
    for i in (0..source.len()).filter(|i| source.is_char_boundary(*i)) {
        image(&source[..i], &|_| None);
    }
    let s = image(source, &|_| None).unwrap();
    let m = s.matrix(48.0, 24.0);
    assert_eq!((apply(&m, (0.0, 0.0)), s.view), ((12.0, 0.0), Some(Rect::new(0.0, 0.0, 24.0, 24.0))));
}

#[test]
fn punkt_odniesienia_przeksztalcen() {
    let one = |attrs: &str| boxes(&format!("<rect x='20' y='20' width='40' height='20' {attrs}/>"))[0];
    // Domyślnie początek układu, a nie środek elementu.
    assert_eq!(one("style='transform:scale(.5)'"), [10, 10, 20, 10]);
    assert_eq!(one("style='transform:scale(.5);transform-origin:center'"), [35, 35, 20, 10]);
    assert_eq!(one("style='transform:scale(.5);transform-origin:center;transform-box:fill-box'"), [30, 25, 20, 10]);
    assert_eq!(one("transform='scale(.5)' transform-origin='20 20'"), [20, 20, 20, 10]);
    // Błędna liczba argumentów unieważnia cały atrybut.
    assert_eq!(one("transform='scale(.5) rotate(10,5)'"), [20, 20, 40, 20]);
}

#[test]
fn domyslny_punkt_odniesienia_to_rog_pudelka() {
    let style = "transform:scale(.5);transform-box:fill-box";
    assert_eq!(boxes(&format!("<rect x='20' y='20' width='40' height='20' style='{style}'/>"))[0], [20, 20, 20, 10]);
}

#[test]
fn filtr_z_dokumentu() {
    use rf_render::{Effect, graph::{Input, Kind}};
    let graph = |body: &str| match &draw(body).nodes[..] {
        [Node::Filter { effects, .. }] => match &effects[..] {
            [Effect::Graph(p)] => p.clone(),
            _ => panic!("inny filtr"),
        },
        _ => panic!("bez filtra"),
    };
    let rect = "<rect x='10' y='20' width='40' height='20' filter='url(#f)'/>";
    // Domyślny obszar wystaje o jedną dziesiątą, a krok bez `in` bierze poprzedni wynik.
    let p = graph(&format!("<filter id='f'><feOffset dx='3' result='a'/><feGaussianBlur stdDeviation='2 4'/><feMerge><feMergeNode in='a'/><feMergeNode in='nic'/></feMerge></filter>{rect}"));
    assert_eq!(p.graph.region, Rect::new(6.0, 18.0, 48.0, 24.0));
    let inputs: Vec<_> = p.graph.steps.iter().map(|s| s.inputs.clone()).collect();
    assert_eq!(inputs, [vec![Input::Source], vec![Input::Step(0)], vec![Input::Step(0), Input::Step(1)]]);
    assert_eq!(p.graph.steps[1].kind, Kind::Blur(2.0, 4.0));
    // Miary w ułamkach prostokąta elementu.
    let p = graph(&format!("<filter id='f' primitiveUnits='objectBoundingBox'><feFlood x='.5' width='.5' height='1'/></filter>{rect}"));
    assert_eq!(p.graph.steps[0].area, Rect::new(30.0, 18.0, 20.0, 20.0));
    // Filtr, którego nie ma, nic nie zmienia.
    assert!(matches!(&draw(rect).nodes[..], [Node::Path { .. }]));
    // Filtr z obrazem samego siebie się nie zapętla.
    let p = graph("<filter id='f'><feImage href='#r'/></filter><rect id='r' width='9' height='9' filter='url(#f)'/>");
    assert_eq!(p.images.len(), 1);
}

#[test]
fn shapes_from_another_file() {
    let file = "<svg xmlns='http://www.w3.org/2000/svg'><style>.b{fill:#00f}</style><symbol id='a' viewBox='0 0 10 10'><rect width='10' height='10' fill='currentColor'/></symbol>\
        <g id='c'><rect class='b' width='4' height='4'/></g><linearGradient id='g'/><use id='loop' href='#loop'/><use id='far' href='other.svg#a'/></svg>";
    let sprite = Rc::new(rf_svg::Sprite::new(file).unwrap());
    let page = |body: &str| {
        let mut doc = rf_html::parse(&format!("<svg style='color:#f00'>{body}</svg>"));
        doc.quirks = rf_dom::Quirks::No;
        let svg = doc.descendants(rf_dom::NodeId::ROOT).find(|&n| doc.tag(n) == Some("svg")).unwrap();
        let (mut cascade, state) = (rf_css::Cascade::new(vec![], (100.0, 100.0), doc.quirks), rf_css::State::default());
        let (style, fonts) = (cascade.style(&doc, svg, None, &state), FONTS.with(Rc::clone));
        let files = |href: &str| href.starts_with("icons.svg").then(|| sprite.clone());
        let mut b = rf_svg::Builder::new(&doc, &mut cascade, &state, &fonts, &|_| None);
        b.sprites = &files;
        paths(&b.scene(svg, &style, (100.0, 100.0)).nodes)
    };
    let rgb = |r, g, b| Some(Color { r, g, b, a: 255 });
    assert_eq!(page("<use href='icons.svg#a' x=10 width=20 height=20 /><use xlink:href='icons.svg#c' />"), [([10, 0, 20, 20], rgb(255, 0, 0)), ([0, 0, 4, 4], rgb(0, 0, 255))]);
    assert_eq!(page("<use href='icons.svg' />").len(), 1);
    assert!(page("<use href='icons.svg#loop' /><use href='icons.svg#far' /><use href='icons.svg#none' /><use href='missing.svg#a' />").is_empty());
}

/// The contents of a pattern start in the corner of its tile, wherever the shape and the tile are.
#[test]
fn a_pattern_starts_in_the_corner_of_its_tile() {
    let tiles = |attrs: &str, content: &str| -> Vec<([i32; 2], Vec<[i32; 4]>)> {
        let s = draw(&format!("<pattern id='p' {attrs}>{content}</pattern><rect x='20' y='40' width='40' height='20' fill='url(#p)'/>"));
        let Some(Node::Group { nodes, .. }) = s.nodes.first() else { panic!("no tiles") };
        let tile = |n: &Node| match n {
            Node::Image { picture: rf_render::Picture::Scene(s), matrix, .. } => Some((apply(matrix, (0.0, 0.0)), paths(&s.nodes))),
            _ => None,
        };
        nodes.iter().filter_map(tile).map(|((x, y), p)| ([x.round() as i32, y.round() as i32], p.into_iter().map(|p| p.0).collect())).collect()
    };
    let units = "<rect width='8' height='9'/>";
    assert_eq!(tiles("width='.5' height='1'", units), [([20, 40], vec![[0, 0, 8, 9]]), ([40, 40], vec![[0, 0, 8, 9]])]);
    assert_eq!(tiles("x='20' y='40' width='40' height='20' patternUnits='userSpaceOnUse'", units), [([20, 40], vec![[0, 0, 8, 9]])]);
    assert_eq!(tiles("width='1' height='1' patternContentUnits='objectBoundingBox'", "<rect width='.5' height='.5'/>"), [([20, 40], vec![[0, 0, 20, 10]])]);
}
