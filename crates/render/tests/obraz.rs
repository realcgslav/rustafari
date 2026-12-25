//! Kolory pojedynczych pikseli po całej drodze od HTML do obrazu.

use rf_css::{Cascade, Sheet, State};
use rf_render::{Frame, Glyphs, View, arrange, outline, render};
use std::rc::Rc;

const W: usize = 100;

/// Kolory podanych punktów strony o rozmiarze 100 na 100, przewiniętej w pionie o `scroll`.
fn pixels(html: &str, css: &str, scroll: f32, at: &[(usize, usize)]) -> Vec<u32> {
    let doc = rf_html::parse(&format!("<!doctype html>{html}"));
    let sheet = Rc::new(Sheet::parse(format!("body {{ margin: 0 }} {css}")));
    let mut cascade = Cascade::new(vec![sheet], (W as f32, W as f32), doc.quirks);
    let fonts = rf_text::Fonts::system();
    let tree = rf_layout::layout(&doc, &mut cascade, &State::default(), &fonts, &|_, _| None, &|_, s, b| outline(s, b, &|_| None), &|_| (0.0, 0.0), None).unwrap();
    let mut list = arrange(&tree);
    let window = rf_render::Rect::new(0.0, scroll, W as f32, W as f32);
    list.settle(&window);
    list.fill(&tree, &window, &fonts, &|_| None, &|_| None, &mut ());
    list.settle(&window);
    let mut frame = Frame::new(W, W);
    let view = View { decode: u64::MAX, scroll: (0.0, scroll), scale: 1.0, marks: &[], caret: None, inner: None, bars: [None; 2] };
    render(&list, &tree, &fonts, &mut Glyphs::default(), view, &mut frame);
    at.iter().map(|&(x, y)| frame.px[y * W + x] & 0xFF_FFFF).collect()
}

const BOX: &str = "<div>";
const RED: &str = "div { width: 40px; height: 40px; background-color: #f00;";

#[test]
fn filtry() {
    let one = |f: &str| pixels(BOX, &format!("{RED} filter: {f} }}"), 0.0, &[(20, 20)])[0];
    assert_eq!(one("invert(1)"), 0x00FFFF);
    assert_eq!(one("brightness(0)"), 0x000000);
    assert_eq!(one("opacity(0)"), 0xFFFFFF);
    // Cień leży obok elementu, a rozmycie wychodzi poza jego krawędź.
    assert_eq!(pixels(BOX, &format!("{RED} filter: drop-shadow(20px 0 0 #00f) }}"), 0.0, &[(20, 20), (50, 20)]), [0xFF0000, 0x0000FF]);
    let p = pixels(BOX, &format!("{RED} margin: 20px; filter: blur(4px) }}"), 0.0, &[(17, 40), (40, 40), (1, 40)]);
    assert!(p[0] != 0xFFFFFF && p[0] != 0xFF0000 && p[1] == 0xFF0000 && p[2] == 0xFFFFFF, "{p:x?}");
}

/// Without a limit each of these would need gigabytes of memory.
#[test]
fn huge_filters_use_a_coarser_grid() {
    let css = |f: &str| format!("div {{ width: 9000px; height: 9000px; margin-left: 50px; background: #f00; filter: {f} }}");
    for f in ["blur(9000px)", "drop-shadow(0 0 9000px #00f)", "blur(1e30px)"] {
        pixels(BOX, &css(f), 0.0, &[(50, 50)]);
    }
    // The source under a huge shadow stays in its place.
    let p = pixels(BOX, &css("drop-shadow(0 0 4000px #00f)"), 0.0, &[(95, 50)]);
    assert_eq!(p, [0xFF0000]);
}

#[test]
fn filtr_tla_dziala_na_to_co_pod_spodem() {
    let css = "body { background: #f00 } div { position: absolute; top: 10px; left: 10px; width: 20px; height: 20px; backdrop-filter: invert(1) }";
    assert_eq!(pixels(BOX, css, 0.0, &[(20, 20), (5, 5)]), [0x00FFFF, 0xFF0000]);
}

#[test]
fn mieszanie_nie_wychodzi_poza_kontekst() {
    let css = |outer: &str| format!("body {{ background: #ff0 }} div {{ {outer} height: 50px }} p {{ margin: 0; height: 50px; background: #0ff; mix-blend-mode: multiply }}");
    assert_eq!(pixels("<div><p>", &css(""), 0.0, &[(10, 10)]), [0x00FF00]);
    assert_eq!(pixels("<div><p>", &css("isolation: isolate;"), 0.0, &[(10, 10)]), [0x00FFFF]);
    assert_eq!(pixels("<div><p>", &css("position: relative; z-index: 0;"), 0.0, &[(10, 10)]), [0x00FFFF]);
    // Strona bez tła nie ma z czym się mieszać.
    assert_eq!(pixels(BOX, &format!("{RED} mix-blend-mode: difference }}"), 0.0, &[(10, 10)]), [0xFF0000]);
}

#[test]
fn przyciecie_ksztaltem() {
    let css = format!("{RED} clip-path: circle(10px at 20px 20px) }}");
    assert_eq!(pixels(BOX, &css, 0.0, &[(20, 20), (20, 5)]), [0xFF0000, 0xFFFFFF]);
    let css = format!("{RED} clip-path: polygon(0 0, 100% 0, 0 100%) }}");
    assert_eq!(pixels(BOX, &css, 0.0, &[(5, 5), (35, 35)]), [0xFF0000, 0xFFFFFF]);
    // Prostokąt na ułamkowej pozycji trafia w te same piksele co tło, a w wierszu liczy się pudełko treści.
    assert_eq!(pixels(BOX, &format!("{RED} margin-left: 8.4px; clip-path: inset(0) }}"), 0.0, &[(7, 5), (8, 5), (47, 5), (48, 5)]), [0xFFFFFF, 0xFF0000, 0xFF0000, 0xFFFFFF]);
    let css = "span { font: 20px/20px monospace; background: #f00; padding: 0 20px; clip-path: inset(0) content-box }";
    assert_eq!(pixels("<span>&nbsp;&nbsp;", css, 0.0, &[(10, 10), (30, 10), (60, 10)]), [0xFFFFFF, 0xFF0000, 0xFFFFFF]);
    // Tak ukrywa się treść przeznaczoną dla czytników ekranu.
    assert_eq!(pixels(BOX, &format!("{RED} clip-path: inset(50%) }}"), 0.0, &[(20, 20)]), [0xFFFFFF]);
}

#[test]
fn warstwy_tla() {
    let tile = "background-image: linear-gradient(#00f, #00f); background-size: 15px 15px;";
    // `space` zostawia 10 px odstępu między dwoma kafelkami, a `round` rozciąga trzy na całość.
    assert_eq!(pixels(BOX, &format!("{RED} {tile} background-repeat: space }}"), 0.0, &[(5, 5), (20, 5), (30, 5)]), [0x0000FF, 0xFF0000, 0x0000FF]);
    assert_eq!(pixels(BOX, &format!("{RED} {tile} background-repeat: no-repeat; background-position-x: right }}"), 0.0, &[(5, 5), (30, 5)]), [0xFF0000, 0x0000FF]);
    // Tło nieruchome liczy położenie od okna, a nie od elementu.
    let fixed = "div { height: 500px; background: linear-gradient(#f00 50px, #00f 50px) fixed }";
    assert_eq!(pixels(BOX, fixed, 30.0, &[(5, 45), (5, 55)]), [0xFF0000, 0x0000FF]);
    let framed = "div { width: 20px; height: 20px; border: 10px solid #0f0; border-image: linear-gradient(#00f, #00f) 1 }";
    assert_eq!(pixels(BOX, framed, 0.0, &[(5, 5), (20, 5), (20, 20)]), [0x0000FF, 0x0000FF, 0xFFFFFF]);
}

#[test]
fn podkreslenie_omija_litery() {
    // Czarny tekst jest niewidoczny, więc widać same linie.
    let row = |css: &str, y: usize| {
        let css = format!("div {{ font: 40px/50px 'Liberation Sans', Arial; color: transparent; text-decoration: underline 4px #f00; {css} }}");
        let at: Vec<_> = (0..W).map(|x| (x, y)).collect();
        pixels("<div>opo", &css, 0.0, &at).iter().map(|c| if *c == 0xFF0000 { '#' } else { '.' }).collect::<String>()
    };
    let lines = |css: &str| (0..60).map(|y| row(css, y)).filter(|r| r.contains('#')).collect::<Vec<_>>();
    let gaps = |r: &str| r.trim_matches('.').split('#').filter(|s| !s.is_empty()).count();
    let l = lines("");
    assert_eq!((l.len(), gaps(&l[0])), (4, 1), "{l:?}");
    assert_eq!(gaps(&lines("text-decoration-skip-ink: none")[0]), 0);
    // Podwójna linia to dwie po 4 px.
    assert_eq!(lines("text-decoration-style: double").len(), 8);
    // Linia nie wchodzi do `inline-block`.
    let css = "div { text-decoration: underline #f00 } i { display: inline-block; font: 40px/50px Arial; color: transparent }";
    let at: Vec<_> = (0..W * 60).map(|i| (i % W, i / W)).collect();
    assert!(!pixels("<div><i>oo", css, 0.0, &at).contains(&0xFF0000));
}

#[test]
fn karta_w_trzech_wymiarach() {
    // Karta z dwiema stronami: po obrocie rodzica widać tylko tę, która patrzy na obserwatora.
    let html = "<div id=k><b class=p></b><b class=t></b></div>";
    let css = |k: &str| {
        format!(
            "#k {{ position: relative; width: 40px; height: 40px; transform-style: preserve-3d; {k} }}
             b {{ position: absolute; inset: 0; backface-visibility: hidden }} .p {{ background: #f00 }} .t {{ background: #00f; transform: rotateY(180deg) }}"
        )
    };
    let see = |k: &str| pixels(html, &css(k), 0.0, &[(20, 20)])[0];
    assert_eq!((see(""), see("transform: rotateY(180deg)"), see("rotate: y 180deg")), (0xFF0000, 0x0000FF, 0x0000FF));
    // Bez wspólnej przestrzeni tylna strona zostaje ukryta niezależnie od obrotu rodzica.
    assert_eq!(see("transform-style: flat; transform: rotateY(180deg)"), 0xFF0000);
    // Perspektywa zwęża oddaloną krawędź, a bliższe dziecko zasłania dalsze mimo kolejności w dokumencie.
    let far = pixels(BOX, "body { perspective: 100px } div { width: 60px; height: 60px; background: #f00; transform-origin: 0 0; transform: translateZ(-100px) }", 0.0, &[(80, 40), (5, 10)]);
    assert_ne!(far, [0xFF0000, 0xFF0000]);
    let near = "#k { transform-style: preserve-3d; position: relative } b { position: absolute; width: 40px; height: 40px } .p { background: #f00; transform: translateZ(5px) } .t { background: #00f; transform: translateZ(1px) }";
    assert_eq!(pixels(html, near, 0.0, &[(20, 20)]), [0xFF0000]);
}

#[test]
fn podkreslenie_w_ramce() {
    // Linia ma leżeć pod tekstem także wtedy, gdy element śródliniowy ma dopełnienie.
    let css = "body { margin: 0; font-size: 20px } u { padding: 20px 0; color: transparent; text-decoration-color: #f00; text-decoration-thickness: 4px }";
    let column: Vec<_> = (0..80).map(|y| (10, y)).collect();
    let line = |css: &str| pixels("<u>xxxx</u>", css, 0.0, &column).iter().position(|c| *c == 0xFF0000);
    assert!(line(css).is_some());
    assert_eq!(line(css), line(&css.replace("padding: 20px 0", "")));
}

/// Dwie kolumny po 40 pikseli z odstępem 20, wysokie na 30.
const COLUMNS: &str = "main { columns: 2; column-gap: 20px; column-rule: 4px solid #00f; column-fill: auto; height: 30px; width: 100px }";

#[test]
fn pudelko_przeciete_miedzy_kolumny() {
    let css = format!("{COLUMNS} div {{ height: 50px; background: #f00 }}");
    let at = [(20, 29), (20, 31), (50, 15), (80, 19), (80, 21)];
    assert_eq!(pixels("<main><div>", &css, 0.0, &at), [0xFF0000, 0xFFFFFF, 0x0000FF, 0xFF0000, 0xFFFFFF]);
    // Obrót w pionie działa na każdą część osobno, więc obie zostają w swoich kolumnach.
    let css = format!("{css} div {{ transform: scaleY(-1) }}");
    assert_eq!(pixels("<main><div>", &css, 0.0, &at), [0xFF0000, 0xFFFFFF, 0x0000FF, 0xFF0000, 0xFFFFFF]);
}

#[test]
fn mysz_trafia_w_kolumne() {
    let doc = rf_html::parse("<!doctype html><main><div></div><p>");
    let sheet = Rc::new(Sheet::parse(format!("body, p {{ margin: 0 }} {COLUMNS} div {{ height: 50px }} p {{ height: 5px }}")));
    let mut cascade = Cascade::new(vec![sheet], (W as f32, W as f32), doc.quirks);
    let fonts = rf_text::Fonts::system();
    let tree = rf_layout::layout(&doc, &mut cascade, &State::default(), &fonts, &|_, _| None, &|_, _, _| None, &|_| (0.0, 0.0), None).unwrap();
    let mut list = arrange(&tree);
    let window = rf_render::Rect::new(0.0, 0.0, W as f32, W as f32);
    list.fill(&tree, &window, &fonts, &|_| None, &|_| None, &mut ());
    list.settle(&window);
    let tag = |x: f32, y: f32| list.hit(&tree, (x, y), (0.0, 0.0)).and_then(|h| tree.boxes[h.id].node).and_then(|n| doc.tag(n));
    assert_eq!([tag(20.0, 25.0), tag(80.0, 10.0), tag(80.0, 22.0), tag(50.0, 10.0)], [Some("div"), Some("div"), Some("p"), Some("main")]);
}

#[test]
fn tekst_wchodzi_na_przezroczysta_czesc_ksztaltu() {
    let css = |shape: &str| format!("div {{ float: left; width: 40px; height: 40px; shape-outside: {shape} }} body {{ line-height: 0 }} b {{ display: inline-block; width: 10px; height: 10px; background: #f00 }}");
    let red = |shape: &str, at: (usize, usize)| pixels("<div></div><b></b>", &css(shape), 0.0, &[at])[0] == 0xFF0000;
    assert!(red("none", (41, 5)) && red("linear-gradient(90deg, #000 50%, transparent 50%)", (21, 5)));
    assert!(red("inset(0 10px 0 0)", (31, 5)) && red("inset(20px 0 0 0)", (1, 5)));
    assert!(red("shape(from 0 0, hline to 25%, vline by 40px, hline to left, close)", (11, 5)));
}

#[test]
fn zasieg_linii() {
    // Które piksele wiersza zajmuje linia, jako początek i koniec.
    let span = |html: &str, css: &str| {
        let css = format!("div {{ font: 20px/30px 'Liberation Sans', Arial; color: transparent; padding-left: 20px; text-decoration: underline 4px #f00; text-decoration-skip-ink: none; {css} }}");
        let at: Vec<_> = (0..W * 40).map(|i| (i % W, i / W)).collect();
        let hit: Vec<_> = pixels(html, &css, 0.0, &at).iter().zip(&at).filter(|p| *p.0 == 0xFF0000).map(|p| p.1.0).collect();
        (hit.iter().min().copied().unwrap_or(0), hit.iter().max().map_or(0, |x| x + 1))
    };
    let (from, to) = span("<div>xxxx", "");
    assert_eq!((from, to), (20, 60));
    assert_eq!(span("<div>xxxx", "text-decoration-inset: 5px"), (25, 55));
    assert_eq!(span("<div>x<b style='font-weight:400'>x</b>xx", "text-decoration-inset: 10px -10px"), (30, 70));
    assert_eq!(span("<div>xxxx", "text-decoration-inset: 25% 0"), (30, 60));
    assert_eq!(span("<div>xxxx", "text-decoration-inset: 50px"), (0, 0));
    // Odstępy na krańcach wiersza nie dostają linii.
    assert_eq!(span("<div>xxxx&nbsp;&nbsp;", ""), (20, 60));
    assert!(span("<div>xxxx&nbsp;&nbsp;", "text-decoration-skip-spaces: none").1 > 65);
}

#[test]
fn cien_podkreslenia() {
    let css = "div { font: 20px/30px Arial; color: transparent; text-decoration: underline 4px #f00; text-decoration-skip-ink: none; text-shadow: 0 20px #00f }";
    let column: Vec<_> = (0..60).map(|y| (5, y)).collect();
    let p = pixels("<div>&#x2014;&#x2014;", css, 0.0, &column);
    let line = |c: u32| p.iter().rposition(|p| *p == c);
    assert_eq!(line(0x0000FF), line(0xFF0000).map(|y| y + 20), "{p:x?}");
}

#[test]
fn potomkowie_kontekstu_w_wierszu() {
    // Element śródliniowy z własnym kontekstem maluje też to, co jest w nim pozycjonowane.
    let css = |own: &str| format!("a {{ position: relative; {own} }} b {{ position: absolute; left: 0; top: 40px; width: 20px; height: 20px; background: #f00 }}");
    let one = |own: &str, text: &str| pixels(&format!("<a>{text}<b></b></a>"), &css(own), 0.0, &[(10, 50)])[0];
    for own in ["", "z-index: 1", "isolation: isolate"] {
        assert_eq!([one(own, "x"), one(own, "")], [0xFF0000; 2], "{own}");
    }
    // Przezroczystość całego elementu obejmuje takiego potomka.
    assert_eq!(one("opacity: 0", "x"), 0xFFFFFF);
}

#[test]
fn a_blurred_shadow_is_the_same_wherever_the_text_stands() {
    let css = |top: i32| format!("div {{ position: absolute; left: 20px; top: {top}px; font: 20px/30px Arial; color: transparent; text-shadow: 0 1px 4px #000 }}");
    let shadow = |top: i32| pixels("<div>&#x2014;&#x2014;", &css(top), 0.0, &(0..60).map(|y| (40, y + top as usize - 10)).collect::<Vec<_>>());
    let whole = shadow(20);
    assert!(whole.iter().any(|p| *p != 0xFFFFFF) && whole[0] == 0xFFFFFF);
    assert_eq!(whole, shadow(45));
    // Cut by the edge of the window it keeps the same pixels in the part that is left.
    let cut = pixels("<div>&#x2014;&#x2014;", &css(-15), 0.0, &(0..30).map(|y| (40, y)).collect::<Vec<_>>());
    assert_eq!(cut, whole[25..55]);
}

/// The bar of a carousel lies over its positioned slides, and under a menu opened over the whole.
#[test]
fn a_bar_lies_over_the_slides_and_under_a_menu() {
    let css = "div { height: 50px; overflow-x: scroll } p { position: relative; margin: 0; width: 200px; height: 50px; background: #00f }
        i { position: absolute; top: 0; left: 0; width: 10px; height: 60px; background: #f00 }";
    let bar = |css: &str| {
        let column = |x| pixels("<div><p></p></div><i></i>", css, 0.0, &(35..50).map(|y| (x, y)).collect::<Vec<_>>());
        let has = |x, own| column(x).iter().any(|&p| p != own);
        [has(5, 0xFF0000), has(20, 0x0000FF)]
    };
    assert_eq!(bar(css), [false, true]);
    // A slide with a level of its own has its bar above it as well, and the menu above both.
    assert_eq!(bar(&format!("{css} p {{ z-index: 3 }} i {{ z-index: 5 }}")), [false, true]);
}

/// Commands are made only for a few windows around the visible one. What comes there from far away has to be among them.
#[test]
fn far_boxes_that_paint_in_the_window() {
    let gap = "<i></i>";
    let base = "i { display: block; height: 3000px } i, div, p, span { margin: 0 } div, p { width: 40px; height: 40px; background: #f00 }";
    let at = |html: &str, css: &str, scroll: f32| pixels(html, &format!("{base} {css}"), scroll, &[(20, 20)])[0];
    // The box itself is reached, and a window away from it there is nothing.
    assert_eq!([at(&format!("{gap}<div></div>{gap}"), "", 3000.0), at(&format!("{gap}<div></div>{gap}"), "", 1000.0)], [0xFF0000, 0xFFFFFF]);
    let first = format!("<div></div>{gap}{gap}");
    for css in [
        "div { transform: translateY(3000px) }",
        "div { position: fixed; top: 0 }",
        "div { position: sticky; top: 0 }",
        "div { box-shadow: 0 3000px #f00 }",
        "div { filter: drop-shadow(0 3000px 0 #f00) }",
        "div { position: relative; top: 3000px }",
        "div { outline: 4000px solid #f00 }",
    ] {
        assert_eq!(at(&first, css, 3000.0), 0xFF0000, "{css}");
    }
    // The parents are far away and small, and only what sticks out of them is seen.
    let deep = format!("<section><section><p></p></section></section>{gap}{gap}");
    for css in ["p { position: absolute; top: 3000px }", "p { margin-top: 3000px }", "p { position: relative; top: 3000px }", "p { float: left; position: relative; top: 3000px }"] {
        assert_eq!(at(&deep, &format!("section {{ height: 0 }} {css}"), 3000.0), 0xFF0000, "{css}");
    }
    // Clipping by an area that isn't the containing block doesn't hold a positioned box.
    let css = "section { height: 10px; overflow: hidden } p { position: absolute; top: 3000px }";
    assert_eq!(at(&deep, css, 3000.0), 0xFF0000);
    // An inline element painted out of the order of its line.
    let line = format!("{gap}<section>a <span><b></b></span></section>{gap}");
    let css = "section { font-size: 0 } span { position: relative; z-index: 1 } b { display: inline-block; width: 40px; height: 40px; background: #f00 }";
    assert_eq!(at(&line, css, 3000.0), 0xFF0000);
}

/// A small window onto something turned that was moved there from far away.
#[test]
fn a_turned_box_in_a_small_clip() {
    let css = "section { position: absolute; left: 80px; top: 80px; width: 10px; height: 10px; overflow: hidden } \
        div { position: absolute; left: -900px; width: 10px; height: 10px; background: #f00; transform: translateX(900px) rotate(45deg) }";
    assert_eq!(pixels("<section><div>", css, 0.0, &[(85, 85), (75, 85)]), [0xFF0000, 0xFFFFFF]);
}

/// Tailwind writes its pills this way.
#[test]
fn an_infinite_radius_makes_a_pill() {
    for r in ["9999px", "calc(infinity * 1px)", "3.4e38px"] {
        assert_eq!(pixels(BOX, &format!("{RED} border-radius: {r} }}"), 0.0, &[(20, 20), (1, 1), (1, 20)]), [0xFF0000, 0xFFFFFF, 0xFF0000], "{r}");
    }
}

/// The shared borders lie over the cells, also positioned ones, but under a box out of the flow that only stands in a row.
#[test]
fn shared_borders_and_a_box_out_of_the_flow() {
    let css = "div { display: table; border-collapse: collapse } p { display: table-row } b { display: table-cell; border: 8px solid #00f; width: 30px; height: 30px } i { position: absolute; left: 0; top: 0; width: 90px; height: 20px; background: #0f0 }";
    let at = [(4, 10), (42, 10), (4, 30), (25, 30)];
    assert_eq!(pixels("<div><p><b></b><b></b><i></i></div>", css, 0.0, &at), [0x00FF00, 0x00FF00, 0x0000FF, 0xFFFFFF]);
    assert_eq!(pixels("<div><p><b style='position: relative; background: #0f0'></b><b></b></div>", css, 0.0, &at), [0x0000FF, 0x0000FF, 0x0000FF, 0x00FF00]);
}
