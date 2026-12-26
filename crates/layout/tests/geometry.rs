//! Położenia pudełek dla małych stron. Wartości wyliczone ze specyfikacji, okno 800x600.

use rf_css::{Cascade, Sheet, State, style::ListStyle};
use rf_dom::NodeId;
use rf_layout::{Frag, Kind, Mark, Natural, Tree, layout};
use rf_text::Fonts;
use std::rc::Rc;

fn page(html: &str) -> (rf_dom::Document, Tree) {
    whole(&format!("<!doctype html>{html}"))
}

fn whole(html: &str) -> (rf_dom::Document, Tree) {
    thread_local!(static FONTS: Fonts = Fonts::system());
    let css = "<style>body{margin:0;font:10px/20px Arial}</style>";
    let doc = rf_html::parse(&match html.strip_prefix("<!doctype html>") {
        Some(rest) => format!("<!doctype html>{css}{rest}"),
        None => format!("{css}{html}"),
    });
    let css: Vec<_> = doc.descendants(NodeId::ROOT).filter(|&n| doc.is_html(n, "style")).map(|n| Rc::new(Sheet::parse(doc.text_content(n)))).collect();
    let mut cascade = Cascade::new(css, (800.0, 600.0), doc.quirks);
    let natural = |n: NodeId, url: Option<&str>| (url.is_some() || doc.is_html(n, "img")).then_some(Natural::fixed(200.0, 100.0));
    let tree = FONTS.with(|f| layout(&doc, &mut cascade, &State::default(), f, &natural, &|_, _, _| None, &|_| (0.0, 0.0), None)).unwrap();
    (doc, tree)
}

/// Sprawdza `[x, y, szerokość, wysokość]` elementów o podanych identyfikatorach.
#[track_caller]
fn check(html: &str, want: &[(&str, [f32; 4])]) {
    check_page(&format!("<!doctype html>{html}"), want);
}

#[track_caller]
fn check_page(html: &str, want: &[(&str, [f32; 4])]) {
    let (doc, tree) = whole(html);
    for (id, rect) in want {
        let node = doc.descendants(NodeId::ROOT).find(|&n| doc.attr(n, "id") == Some(id));
        let b = tree.boxes.iter().filter(|b| !matches!(b.kind, Kind::Text(_))).find(|b| b.node == node).unwrap_or_else(|| panic!("brak {id}"));
        let got = [b.x, b.y, b.w, b.h];
        assert!(got.iter().zip(rect).all(|(a, b)| (a - b).abs() < 0.6), "#{id}: jest {got:?}, ma być {rect:?}\n{html}");
    }
}

fn line_texts(html: &str) -> Vec<usize> {
    let (_, tree) = page(html);
    let glyphs = |f: &Frag| if let Frag::Text { runs, .. } = f { runs.iter().map(|r| r.glyphs.len()).sum() } else { 0 };
    tree.boxes.iter().flat_map(|b| &b.lines).map(|l| l.frags.iter().map(glyphs).sum()).collect()
}

#[test]
fn bloki_i_marginesy() {
    check("<div id=a style='width:50%;padding:10px;border:5px solid;height:40px'></div>", &[("a", [0., 0., 430., 70.])]);
    check("<div id=a style='width:50%;padding:10px;border:5px solid;box-sizing:border-box;margin:0 auto'></div>", &[("a", [200., 0., 400., 30.])]);
    // Wspólna krawędź: szersza wygrywa, a komórki dostają po połowie. Liczby zmierzone w Chromium.
    check(
        "<table style='border-collapse:collapse'><td id=a style='border:4px solid;padding:0;width:50px'>x<td id=b style='border:2px solid;padding:0;width:50px'>x</table>",
        &[("a", [2., 2., 54., 24.]), ("b", [56., 2., 53., 24.])],
    );
    // Spacje wewnątrz `nowrap` liczą się do najmniejszej szerokości, a końcowa nie.
    check("<div style='width:0;white-space:nowrap'><div id=a style='width:min-content'><b>aa</b> i <b>aa</b> </div></div>", &[("a", [0., 0., 30.02, 20.])]);
    // Obraz z `max-width` w procentach nie narzuca minimum.
    check("<div style='display:flex;width:50px'><div id=a><img width=60 height=60 style='max-width:100%;display:block'></div><div id=b style='flex:0 0 20px'></div></div>", &[("a", [0., 0., 30., 60.])]);
    // Margines dziecka zostaje w elemencie siatki albo flexa, nawet gdy dziecko jest puste.
    check("<div style='display:grid'><div id=a><div style='margin:24px 0'></div></div></div>", &[("a", [0., 0., 800., 24.])]);
    check("<div style='display:flex'><div id=a><p id=b style='margin:10px 0'>x</p></div></div>", &[("a", [0., 0., 5., 40.]), ("b", [0., 10., 5., 20.])]);
    // Elementy pływające z `clear` stoją pod sobą, więc nie sumują szerokości.
    let float = |css: &str, w: f32| check(&format!("<style>i{{float:left;width:30px;height:10px;{css}}}</style><div id=a style='float:left'><i></i><i></i><i style='float:right;clear:none'></i></div>"), &[("a", [0., 0., w, if w < 90. { 20. } else { 10. }])]);
    float("", 90.);
    float("clear:left", 60.);
    // Marginesy sąsiadów łączą się, a ujemne odejmują.
    check("<p style='margin:20px 0'>a<p id=b style='margin:30px 0'>b<p id=c style='margin:-10px 0'>c", &[("b", [0., 70., 800., 20.]), ("c", [0., 110., 800., 20.])]);
    // Margines pierwszego dziecka wychodzi poza rodzica, chyba że rodzic ma dopełnienie.
    check("<div id=a><p id=b style='margin:30px 0'>x</p></div><div id=c>y</div>", &[("a", [0., 30., 800., 20.]), ("b", [0., 30., 800., 20.]), ("c", [0., 80., 800., 20.])]);
    check("<div id=a style='padding:1px'><p id=b style='margin:30px 0'>x</p></div>", &[("a", [0., 0., 800., 82.]), ("b", [1., 31., 798., 20.])]);
    check("<div id=a style='overflow:hidden'><p style='margin:30px 0'>x</p></div>", &[("a", [0., 0., 800., 80.])]);
    // Puste pudełko nie rozdziela marginesów.
    check("<p style='margin:10px 0'>a</p><div style='margin:25px 0'></div><p id=b style='margin:10px 0'>b", &[("b", [0., 55., 800., 20.])]);
    check("<div id=a style='max-width:300px;min-height:50px;width:900px'></div>", &[("a", [0., 0., 300., 50.])]);
    check("<div style='height:200px'><div id=a style='height:50%;width:calc(100% - 100px)'></div></div>", &[("a", [0., 0., 700., 100.])]);
}

#[test]
fn elementy_plywajace() {
    let f = "<div id=f style='float:left;width:100px;height:50px'></div>";
    check(&format!("{f}<p id=p style='margin:0'>tekst</p><div id=c style='clear:both'>x</div>"), &[("f", [0., 0., 100., 50.]), ("p", [0., 0., 800., 20.]), ("c", [0., 50., 800., 20.])]);
    check(&format!("{f}<div id=b style='overflow:hidden'>x</div>"), &[("b", [100., 0., 700., 20.])]);
    check("<div style='float:right;width:500px;height:10px'></div><div id=a style='float:left;width:400px;height:10px'></div>", &[("a", [0., 10., 400., 10.])]);
    check(&format!("<div id=a style='display:flow-root'>{f}</div><div id=b>{}</div>", f.replace("id=f", "")), &[("a", [0., 0., 800., 50.]), ("b", [0., 50., 800., 0.])]);
    let (_, t) = page(&format!("{f}<p style='margin:0'>tekst"));
    let x = t.boxes.iter().flat_map(|b| &b.lines).flat_map(|l| &l.frags).find_map(|f| if let Frag::Text { x, .. } = f { Some(*x) } else { None });
    assert_eq!(x, Some(100.0), "tekst opływa element");
}

/// Słowo, które wolno dzielić, wypełnia szczelinę obok elementów pływających, jeśli mieści się w niej choć jeden znak.
#[test]
fn slowo_w_szczelinie() {
    let page = |style: &str, gap: f32| {
        format!("<div style='width:100px;{style}'><div style='float:left;width:{}px;height:40px'></div><div style='float:right;width:50px;height:40px'></div><p id=t style='margin:0'><b id=b style='display:inline-block;width:0'></b>mmmmm</p></div>", 50.0 - gap)
    };
    let rows = |style: &str, gap: f32| line_texts(&page(style, gap)).len();
    assert_eq!(rows("", 20.0), 2);
    assert!(rows("overflow-wrap:break-word", 20.0) > 2);
    assert_eq!(rows("overflow-wrap:break-word", 20.0), rows("word-break:break-word", 20.0));
}

/// Każdy poziom układa dziecko na próbę i ostatecznie. Bez pamięci 40 poziomów to 2^40 układów, więc test by się nie skończył.
#[test]
fn glebokie_zagniezdzenie() {
    for style in [
        "display:flex",
        "display:flex;flex-direction:column",
        "display:grid",
        // Items with their own height, a shared last baseline, wrapping and masonry each measure the child in their own way.
        "display:flex;flex-direction:column;height:100%",
        "display:flex;flex-direction:column;flex:1",
        "display:flex;align-items:last baseline",
        "display:flex;flex-wrap:wrap",
        "display:flex;align-items:flex-start",
        "display:grid-lanes",
        "display:inline-flex",
    ] {
        let depth = 40;
        let html = format!("{}<p id=x style='margin:0'>a</p>{}", format!("<div style='{style}'><i style='height:30px'></i>").repeat(depth), "</div>".repeat(depth));
        let (doc, tree) = page(&html);
        let x = doc.descendants(NodeId::ROOT).find(|&n| doc.attr(n, "id") == Some("x"));
        assert!(tree.boxes.iter().any(|b| b.node == x && b.h >= 20.0), "{style}");
    }
}

#[test]
fn wiersze() {
    // „aaaa” w Arial 10 px ma 22,24 px, a spacja 2,78 px.
    assert_eq!(line_texts("<div style='width:50px'>aaaa aaaa aaaa</div>"), [9, 4]);
    assert_eq!(line_texts("<div style='width:30px'>aaaa <b>aa</b>aaaa</div>"), [4, 6]);
    assert_eq!(line_texts("<div style='width:30px;white-space:nowrap'>aaaa aaaa</div>"), [9]);
    // O łamaniu między elementami decyduje wspólny przodek, a nie `nowrap` samych elementów.
    assert_eq!(line_texts("<style>i{white-space:nowrap}</style><div style='width:30px'><i>aa aa</i> <i>aa aa</i></div>"), [5, 5]);
    assert_eq!(line_texts("<div style='width:30px;white-space:nowrap'>aaaa <b style='white-space:normal'>aa aa</b></div>"), [7, 2]);
    assert_eq!(line_texts("<pre style='margin:0'>a\n\nbb</pre>"), [1, 0, 2]);
    assert_eq!(line_texts("<div style='width:20px;overflow-wrap:anywhere'>aaaaaa</div>"), [3, 3]);
    assert_eq!(line_texts("  a   b <br> c "), [3, 1]);
    check("<div id=a style='width:50px'>aaaa aaaa aaaa</div>", &[("a", [0., 0., 50., 40.])]);
    check("<div style='text-align:center'><span id=a style='display:inline-block;width:100px;height:30px'></span></div>", &[("a", [350., 0., 100., 30.])]);
    check("<div id=a style='float:left'>aaaa <b style='padding:0 5px'>aa</b></div>", &[("a", [0., 0., 46.1, 20.])]);
    // Obraz stoi na linii bazowej, więc pod nim zostaje miejsce na ogonki liter.
    check("<div id=a><img id=i></div>", &[("i", [0., 0., 200., 100.]), ("a", [0., 0., 800., 107.])]);
    check("<div id=a><img id=i style='display:block;max-width:50%;width:1000px;height:auto'></div>", &[("i", [0., 0., 400., 200.]), ("a", [0., 0., 800., 200.])]);
    // Blok w elemencie śródliniowym.
    check("<a id=a><div id=b>x</div></a>", &[("a", [0., 0., 800., 20.]), ("b", [0., 0., 800., 20.])]);
}

#[test]
fn pozycjonowanie() {
    let r = |s: &str| format!("<div style='position:relative;width:400px;height:200px;margin:10px;border:1px solid'><div id=a style='position:absolute;{s}'></div></div>");
    check(&r("right:10px;bottom:20px;width:50px;height:30px"), &[("a", [351., 161., 50., 30.])]);
    check(&r("inset:10px"), &[("a", [21., 21., 380., 180.])]);
    check(&r("inset:0;margin:auto;width:100px;height:50px"), &[("a", [161., 86., 100., 50.])]);
    check(&r("left:50%;width:10%;height:50%"), &[("a", [211., 11., 40., 100.])]);
    check("<p style='margin:0'>x</p><div id=a style='position:absolute'>aaaa</div><p id=b style='margin:0'>y", &[("a", [0., 20., 22.2, 20.]), ("b", [0., 20., 800., 20.])]);
    check("<div id=a style='position:relative;top:5px;left:-3px'>x</div><div id=b>y</div>", &[("a", [-3., 5., 800., 20.]), ("b", [0., 20., 800., 20.])]);
    check("<div style='margin:50px'><div id=a style='position:fixed;right:0;top:0;width:10px;height:10px'></div></div>", &[("a", [790., 0., 10., 10.])]);
}

#[test]
fn flex() {
    let f = |c: &str, i: &str| format!("<div id=c style='display:flex;width:600px;{c}'>{i}</div>");
    let item = |id: &str, s: &str| format!("<div id={id} style='{s}'></div>");
    check(&f("", &(item("a", "flex:1;height:10px") + &item("b", "flex:2") + &item("d", "width:150px"))), &[("a", [0., 0., 150., 10.]), ("b", [150., 0., 300., 10.]), ("d", [450., 0., 150., 10.])]);
    check(&f("gap:20px;justify-content:center;align-items:center;height:100px", &(item("a", "width:100px;height:50px") + &item("b", "width:100px;height:20px"))), &[("a", [190., 25., 100., 50.]), ("b", [310., 40., 100., 20.])]);
    check(&f("justify-content:space-between", &(item("a", "width:100px") + &item("b", "width:100px") + &item("d", "width:100px"))), &[("b", [250., 0., 100., 0.]), ("d", [500., 0., 100., 0.])]);
    check(&f("flex-wrap:wrap", &(item("a", "width:400px;height:10px") + &item("b", "width:400px;height:20px"))), &[("b", [0., 10., 400., 20.]), ("c", [0., 0., 600., 30.])]);
    check(&f("", &(item("a", "width:400px") + &item("b", "width:400px;flex-shrink:3"))), &[("a", [0., 0., 350., 0.]), ("b", [350., 0., 250., 0.])]);
    check(&f("", &(item("a", "width:50px") + &item("b", "margin-left:auto;width:50px"))), &[("b", [550., 0., 50., 0.])]);
    check(&f("flex-direction:row-reverse", &(item("a", "width:50px") + &item("b", "width:70px"))), &[("a", [550., 0., 50., 0.]), ("b", [480., 0., 70., 0.])]);
    check(&f("", &(item("a", "width:50px;order:2") + &item("b", "width:70px"))), &[("a", [70., 0., 50., 0.])]);
    // Kolumna z `min-height`: środek rozpycha stopkę na dół.
    check(&f("flex-direction:column;min-height:300px", &(item("a", "height:50px") + &item("b", "flex:1") + &item("d", "height:30px"))), &[("b", [0., 50., 600., 220.]), ("d", [0., 270., 600., 30.])]);
    // Element nie zwęża się poniżej swojej treści.
    check("<div style='display:flex;width:30px'><div id=a>aaaa</div><div id=b style='width:50px'></div></div>", &[("a", [0., 0., 22.2, 20.]), ("b", [22.2, 0., 7.8, 20.])]);
}

#[test]
fn grid() {
    let g = |c: &str, n: usize| format!("<div id=c style='display:grid;width:600px;{c}'>{}</div>", (0..n).map(|i| format!("<div id=i{i} style='height:10px'></div>")).collect::<String>());
    check(&g("grid-template-columns:100px 1fr 2fr;gap:10px", 4), &[("i1", [110., 0., 160., 10.]), ("i2", [280., 0., 320., 10.]), ("i3", [0., 20., 100., 10.]), ("c", [0., 0., 600., 30.])]);
    check(&g("grid-template-columns:repeat(auto-fill,minmax(180px,1fr))", 4), &[("i1", [200., 0., 200., 10.]), ("i3", [0., 10., 200., 10.])]);
    check(&g("grid-template-columns:repeat(auto-fit,minmax(100px,1fr))", 2), &[("i1", [300., 0., 300., 10.])]);
    check(
        "<div style='display:grid;width:600px;grid:\"h h\" 30px \"s m\" 1fr / 200px 1fr;height:200px'><div id=m style='grid-area:m'></div><div id=h style='grid-area:h'></div><div id=s style='grid-area:s'></div></div>",
        &[("h", [0., 0., 600., 30.]), ("s", [0., 30., 200., 170.]), ("m", [200., 30., 400., 170.])],
    );
    check(
        "<div style='display:grid;width:300px;grid-template-columns:repeat(3,1fr);grid-auto-rows:20px'><div id=a style='grid-column:2/-1'></div><div id=b style='grid-row:span 2'></div><div id=d></div></div>",
        &[("a", [100., 0., 200., 20.]), ("b", [0., 20., 100., 40.]), ("d", [100., 20., 100., 20.])],
    );
    check(&g("grid-template-columns:100px 100px;justify-content:center;place-items:center;height:50px", 1), &[("i0", [250., 20., 0., 10.])]);
}

#[test]
fn podsiatka() {
    // Podsiatka leży na liniach rodzica, a jej dopełnienie skraca pierwszą ścieżkę.
    let html = |c: &str| {
        format!("<div style='display:grid;width:320px;grid-template-columns:50px 100px 150px;gap:10px'><div id=s style='display:grid;grid-column:2/-1;grid-template-columns:subgrid;padding-left:5px;{c}'><p id=a style='height:10px;margin:0'></p><p id=b style='margin:0'></p></div></div>")
    };
    check(&html(""), &[("s", [60., 0., 260., 10.]), ("a", [65., 0., 95., 10.]), ("b", [170., 0., 150., 10.])]);
    // Większy odstęp podsiatki po połowie zabiera sąsiednim ścieżkom.
    check(&html("gap:30px"), &[("a", [65., 0., 85., 10.]), ("b", [180., 0., 140., 10.])]);
}

#[test]
fn siatka_z_torami() {
    let g = |c: &str| {
        let items: String = [30, 10, 20, 40].iter().enumerate().map(|(i, h)| format!("<div id=i{i} style='height:{h}px'></div>")).collect();
        format!("<div id=c style='display:grid-lanes;width:300px;grid-template-columns:repeat(3,100px);{c}'>{items}</div>")
    };
    // Czwarty element trafia pod najkrótszy tor.
    check(&g(""), &[("i3", [100., 10., 100., 40.]), ("c", [0., 0., 300., 50.])]);
    check(&g("grid-lanes-direction:column fill-reverse;height:100px"), &[("i0", [0., 70., 100., 30.]), ("i3", [100., 50., 100., 40.])]);
    check(&g("grid-lanes-direction:column track-reverse"), &[("i0", [200., 0., 100., 30.]), ("i3", [100., 10., 100., 40.])]);
}

#[test]
fn tabele() {
    let t = "<table id=t cellspacing=0 cellpadding=0 width=300><tr><td id=a width=100>x<td id=b>y<tr><td id=c colspan=2 height=50>z</table>";
    check(t, &[("t", [0., 0., 300., 70.]), ("a", [0., 0., 100., 20.]), ("b", [100., 0., 200., 20.]), ("c", [0., 20., 300., 50.])]);
    check("<table id=t><tr><td id=a>aaaa<td id=b>aa</table>", &[("a", [2., 2., 24.2, 22.]), ("b", [28.2, 2., 13.1, 22.]), ("t", [0., 0., 43.4, 26.])]);
    check("<table cellspacing=0 cellpadding=0><tr><td id=a rowspan=2>a<td style='height:30px'>b<tr><td id=d style='height:40px'>c</table>", &[("a", [0., 0., 5.6, 70.]), ("d", [5.6, 30., 5.6, 40.])]);
    check("<style>table{border-collapse:collapse}td{border:1px solid;padding:0;width:50px}</style><table id=t><tr><td id=a>a<td id=b>b</table>", &[("a", [0.5, 0.5, 51., 21.]), ("b", [51.5, 0.5, 51., 21.]), ("t", [0., 0., 103., 22.])]);
    check("<table id=t cellspacing=0 cellpadding=0 style='width:200px'><caption id=c>podpis</caption><tr><td id=a>x</table>", &[("c", [0., 0., 200., 20.]), ("a", [0., 20., 200., 20.])]);
    check("<table width=100% cellspacing=0 cellpadding=0><tr><td id=a width=25%>x<td id=b>y</table>", &[("a", [0., 0., 200., 20.]), ("b", [200., 0., 600., 20.])]);
}

/// Pudełko, które nie mieści się obok elementu pływającego, schodzi pod niego. Liczby zmierzone w Chromium.
#[test]
fn miejsce_obok_plywajacych() {
    let side = "<div style='width:400px'><div style='float:right;width:150px;height:60px'></div>";
    let wide = "<div style='width:260px;height:20px'></div>";
    let cell = "border-spacing:0' cellpadding=0";
    check(&format!("{side}<table id=a style='width:50%;{cell}><td>{wide}</table></div>"), &[("a", [0., 60., 260., 20.])]);
    check(&format!("{side}<table id=a style='width:50%;{cell}><td>a</table></div>"), &[("a", [0., 0., 200., 20.])]);
    check(&format!("{side}<div id=a style='overflow:hidden;min-width:260px'>a</div></div>"), &[("a", [0., 60., 400., 20.])]);
    check(&format!("{side}<div id=a style='overflow:hidden'>{wide}</div></div>"), &[("a", [0., 0., 250., 20.])]);
    check(&format!("{side}<img id=a style='display:block;width:260px;height:20px'></div>"), &[("a", [0., 60., 260., 20.])]);
}

#[test]
fn nielamliwy_tekst() {
    // Ujemny margines za ostatnim słowem robi mu miejsce.
    assert_eq!(line_texts("<div style='width:50px'><span style='margin-right:-70px'>aaaaaaaaaa bbbbbbbbbb</span></div>").len(), 1);
    // Element pływający nie staje obok wiersza, którego dalsza część zajmie to miejsce.
    let float = "<b id=a style='float:right;width:30px;height:9px'></b>";
    check(&format!("<div style='width:60px;white-space:nowrap'>aa {float}bbbbbbbbbbbbbbbbbbbb</div>"), &[("a", [30., 20., 30., 9.])]);
    check(&format!("<div style='width:60px;white-space:nowrap'>aa {float}b</div>"), &[("a", [30., 0., 30., 9.])]);
}

/// The list of messages in Gmail: a dash that floats, and after it a text too long for the line. In a block that never breaks
/// its lines Chrome leaves the text beside the float, and elsewhere it goes below.
#[test]
fn text_that_never_breaks_stays_beside_a_float() {
    let (long, float) = ("aaaaaaaaaa bbbbbbbbbb", "<b style='float:left;width:30px;height:20px'></b>");
    check(&format!("<div id=a style='width:60px;white-space:nowrap'>{float}{long}</div>"), &[("a", [0., 0., 60., 20.])]);
    check(&format!("<div id=a style='width:60px'>{float}<span style='white-space:nowrap'>{long}</span></div>"), &[("a", [0., 0., 60., 40.])]);
    check(&format!("<div id=a style='width:60px'>{float}aaaaaaaaaa</div>"), &[("a", [0., 0., 60., 40.])]);
}

/// Komponent układa swój cień, a treść strony trafia w sloty. Dziecko bez slotu znika.
#[test]
fn komponent_ze_slotami() {
    let shadow = "<template shadowrootmode=open><div style='padding:10px'><slot name=n><i>zapas</i></slot></div><div style='padding-left:30px'><slot></slot></div></template>";
    check(
        &format!("<div style='width:100px'>{shadow}<p id=a style='margin:0'>x</p><p id=b slot=n style='margin:0;height:50px'>x</p></div><p id=c style='margin:0'>x"),
        &[("b", [10., 10., 80., 50.]), ("a", [30., 70., 70., 20.]), ("c", [0., 90., 800., 20.])],
    );
    let (doc, tree) = page(&format!("<div>{shadow}<p id=a slot=brak>x</p></div>"));
    let a = doc.descendants(NodeId::ROOT).find(|&n| doc.attr(n, "id") == Some("a"));
    assert!(tree.boxes.iter().all(|b| b.node != a));
}

/// Spacja kończąca wiersz nie poszerza elementu, w którym stoi, a jego prawy odstęp przylega do tekstu.
#[test]
fn spacja_na_koncu_elementu() {
    let link = |inner: &str| {
        let (_, tree) = page(&format!("<p style='margin:0;text-align:right'>{inner}</p>"));
        let boxes = tree.boxes.iter().flat_map(|b| &b.lines).flat_map(|l| &l.frags);
        boxes.filter_map(|f| if let Frag::Box { x, w, .. } = f { Some((x.round(), w.round())) } else { None }).next().unwrap()
    };
    // Litera B ma 6,67 px, a spacja 2,78 px.
    assert_eq!(link("<a style='padding:0 7px'>B </a>"), (779., 21.));
    assert_eq!(link("<a>B<i> </i></a> "), (793., 7.));
    assert_eq!(link("<a>B </a>B"), (784., 9.));
}

#[test]
fn wyrownanie_wierszy() {
    let words = |css: &str| line_texts(&format!("<p style='margin:0;width:135px;{css}'>aaaa aaaa aaaa aaaa aaaa aaaa"));
    assert_eq!(words(""), [24, 4]);
    // Równoważenie nie dodaje wierszy, tylko wyrównuje ich długość.
    assert_eq!(words("text-wrap:balance"), [14, 14]);
    // `pretty` nie zostawia ostatniego słowa samego.
    assert_eq!(words("text-wrap:pretty"), [19, 9]);
    assert_eq!(words("text-wrap:nowrap balance"), [29]);
}

#[test]
fn miekki_lacznik_i_tabulator() {
    let page = |css: &str, t: &str| line_texts(&format!("<p style='margin:0;{css}'>{t}"));
    // Pierwszy wiersz ma sześć liter i dopisany łącznik.
    assert_eq!(page("width:40px", "aaaaaa&shy;aaaaaa")[0], 7);
    assert_eq!(page("width:40px;hyphens:none", "aaaaaa&shy;aaaaaa").len(), 1);
    assert_eq!(page("width:30px;line-break:anywhere", "aaaaaaaaaa").len(), 2);
    // Tabulator liczy się od początku wiersza, a nie od początku elementu, w którym stoi.
    check("<pre style='margin:0;font:10px Arial;tab-size:40px'>aaa<i>a\t</i><b id=a style='display:inline-block;width:5px;height:5px'></b></pre>", &[("a", [40., 4., 5., 5.])]);
    check("<pre style='margin:0;font:10px Arial'>a\t<b id=a style='display:inline-block;width:5px;height:5px'></b></pre>", &[("a", [22.2, 4., 5., 5.])]);
    check("<pre style='margin:0;font:10px Arial;tab-size:40px'>a\t<b id=a style='display:inline-block;width:5px;height:5px'></b></pre>", &[("a", [40., 4., 5., 5.])]);
}

#[test]
fn pismo_od_prawej() {
    let b = |id: &str, css: &str| format!("<b id={id} style='display:block;height:10px;{css}'></b>");
    let page = |css: &str, kids: &str| format!("<div dir=rtl style='width:300px;{css}'>{kids}</div>");
    // Blok przylega do prawej, a marginesy logiczne liczą się od niej.
    check(&page("", &(b("a", "width:100px") + &b("c", "width:100px;margin-inline-start:20px"))), &[("a", [200., 0., 100., 10.]), ("c", [180., 10., 100., 10.])]);
    check(&page("display:grid;grid-template-columns:100px 50px", &(b("a", "") + &b("c", "width:10px"))), &[("a", [200., 0., 100., 10.]), ("c", [190., 0., 10., 10.])]);
    for display in ["grid", "grid-lanes"] {
        let grid = |css: &str| page(&format!("display:{display};position:relative;grid-template-columns:100px 50px"), &b("a", css));
        for (css, x) in [("width:40px", 260.), ("width:40px;margin-left:auto", 260.), ("width:40px;margin-right:auto", 200.), ("width:40px;justify-self:left", 200.), ("width:40px;grid-column:2", 160.), ("width:40px;grid-column:2;justify-self:end", 150.)] {
            check(&grid(css), &[("a", [x, 0., 40., 10.])]);
        }
        // Bez linii końcowej obszar sięga krawędzi kontenera.
        check(&grid("position:absolute;grid-column:2;left:0;right:0"), &[("a", [0., 0., 200., 10.])]);
        check(&grid("position:absolute;grid-column:2;width:20px"), &[("a", [180., 0., 20., 10.])]);
    }
    check(&page("display:flex;flex-direction:column", &b("a", "width:40px")), &[("a", [260., 0., 40., 10.])]);
    check(&page("position:relative", &b("a", "position:absolute;width:40px")), &[("a", [260., 0., 40., 10.])]);
    check(&page("", "<table style='border-spacing:0'><td id=a style='padding:0;width:30px;height:5px'><td id=c style='padding:0;width:40px'></table>"), &[("a", [270., 0., 30., 5.]), ("c", [230., 0., 40., 5.])]);
    // Procent przesunięcia odnosi się do rodzica, a nie do najbliższego elementu pozycjonowanego.
    check(&b("a", "width:100px;margin-left:50px;position:relative;left:10%").replace("<b", "<div style='width:200px'><b"), &[("a", [70., 0., 100., 10.])]);
}

#[test]
fn kolejnosc_dwukierunkowa() {
    use rf_layout::{backwards, clusters, x_at};
    let frags = |html: &str| {
        let (_, tree) = page(html);
        let of = |f: &Frag| if let Frag::Text { x, w, runs, .. } = f { Some((*x, *w, clusters(runs).unwrap(), backwards(runs), x_at(runs, clusters(runs).unwrap().0))) } else { None };
        tree.boxes.iter().flat_map(|b| &b.lines).flat_map(|l| &l.frags).filter_map(of).collect::<Vec<_>>()
    };
    let f = frags("<p style='margin:0'>ab אבג cd</p>");
    assert_eq!(f.iter().map(|f| (f.2, f.3)).collect::<Vec<_>>(), [((0, 2), false), ((3, 7), true), ((9, 11), false)]);
    // Miejsce przed pierwszą literą hebrajską leży po prawej stronie słowa.
    assert!((f[1].4 - f[1].1).abs() < 0.01 && f[0].0 < f[1].0 && f[1].0 < f[2].0);
    // W akapicie od prawej wiersz kończy się przy prawej krawędzi, a kolejność części się odwraca.
    let f = frags("<p dir=rtl style='margin:0;width:200px'>אבג cd</p>");
    assert!(!f[0].3 && f[0].2.0 == 7 && (f.last().unwrap().0 + f.last().unwrap().1 - 200.0).abs() < 0.1);
}

/// Rozmiary zmierzone w Chromium. Rodzic ma `font: 16px serif`, a kontrolki 13,33 px Arial.
#[test]
fn kontrolki() {
    let one = |html: &str, rect: [f32; 4]| check(&format!("<style>div{{font:16px 'Liberation Serif'}}div>*{{font:13.3333px Arial}}</style><div>{html}</div>"), &[("a", rect)]);
    one("<input id=a>", [0., 0., 185., 21.]);
    one("<input id=a size=5>", [0., 0., 65., 21.]);
    one("<input id=a style='font:16px Arial'>", [0., 0., 215., 24.]);
    // Styl strony wyłącza natywny wygląd, ale nie zmienia rozmiaru.
    one("<input id=a style='background:red'>", [0., 0., 185., 21.]);
    one("<input id=a style='padding:5px;border:3px solid'>", [0., 0., 193., 31.]);
    one("<button id=a>Przycisk</button>", [0., 0., 65.6, 21.]);
    one("<button id=a></button>", [0., 11., 16., 6.]);
    one("<select id=a></select>", [0., 0., 22., 19.]);
    one("<select id=a multiple><option>a<option>bbb</select>", [0., 0., 28.25, 69.94]);
    one("<textarea id=a rows=2 style='line-height:30px'></textarea>", [0., 0., 181., 66.]);
    one("<input id=a type=checkbox>", [4., 3., 13., 13.]);
    one("<input id=a type=range>", [2., 2., 129., 16.]);
    one("<input id=a type=file>", [0., 0., 253., 21.]);
    one("<input id=a type=color>", [0., 0., 50., 27.]);
    // Legenda leży na ramce i ma szerokość swojej treści.
    check(
        "<fieldset id=a style='font:13.3333px Arial'><legend id=b>L</legend><p id=c style='margin:0'>x</fieldset>",
        &[("a", [2., 0., 796., 45.]), ("b", [14., 0., 11.4, 15.]), ("c", [14., 19.7, 772., 15.])],
    );
}

/// Bez `<!doctype>` wysokość wiersza daje tylko to, co naprawdę zawiera tekst.
#[test]
fn wiersze_w_trybie_zgodnosci() {
    let img = "<div id=a><img></div>";
    check(img, &[("a", [0., 0., 800., 107.])]);
    check_page(img, &[("a", [0., 0., 800., 100.])]);
    let span = "<div id=a><span style='line-height:12px'>x</span></div>";
    check(span, &[("a", [0., 0., 800., 20.])]);
    check_page(span, &[("a", [0., 0., 800., 12.])]);
    check_page("<div id=a>x <span style='line-height:12px'>x</span></div>", &[("a", [0., 0., 800., 20.])]);
    // Wysokości zmierzone w Chromium.
    let css = "<style>span{line-height:12px}i{display:inline-block;width:30px;height:30px}ul{margin:0}</style>";
    for (html, h) in [
        ("<div id=a><span><br></span></div>", 12.),
        ("<div id=a><br></div>", 20.),
        ("<div id=a><span>x</span><br></div>", 12.),
        ("<div id=a><span>x</span><br><i></i></div>", 42.),
        ("<div id=a><i></i> <i></i></div>", 37.),
        ("<div id=a><span>x</span> <span>y</span></div>", 20.),
        ("<div id=a><span style='padding:0 1px'><i></i></span></div>", 33.),
        ("<div id=a><span style='border-left:1px solid'></span></div>", 12.),
    ] {
        check_page(&format!("{css}{html}"), &[("a", [0., 0., 800., h])]);
    }
    check_page(&format!("{css}<ul><li id=a><span>x</span></li><li id=b><i></i></li><li id=c></li></ul>"), &[("a", [40., 0., 760., 20.]), ("b", [40., 20., 760., 37.]), ("c", [40., 57., 760., 20.])]);
}

/// Tło, marginesy i szerokość elementu śródliniowego nie obejmują bloku w środku, tylko części obok niego.
#[test]
fn blok_w_elemencie_srodliniowym() {
    check("<span style='width:50px;margin:20px;padding:0 10px'><div id=b>x</div></span>", &[("b", [0., 20., 800., 20.])]);
    let (_, tree) = page("<span style='background:red;padding-left:10px'>ab<div>x</div>cd</span>");
    let parts: Vec<_> = tree.boxes.iter().flat_map(|b| &b.lines).flat_map(|l| &l.frags).filter_map(|f| if let Frag::Box { x, w, .. } = f { Some((*x, *w)) } else { None }).collect();
    assert_eq!(parts.len(), 2);
    assert_eq!((parts[0].0, parts[1].0), (0.0, 0.0));
    assert!(parts[0].1 > parts[1].1 + 5.0, "lewe dopełnienie ma tylko pierwsza część: {parts:?}");
}

#[test]
fn a_closed_details_shows_only_its_summary() {
    let css = "<style>details * { display: block !important }</style>";
    for (open, h) in [("", 20.), ("open", 80.)] {
        check(&format!("{css}<details id=a {open}><i>x</i>text<summary id=s>x</summary><summary>y</summary></details>"), &[("a", [0., 0., 800., h])]);
    }
}

#[test]
fn the_content_of_details_is_one_box() {
    // Without a summary there is a label.
    check("<details id=a>x</details>", &[("a", [0., 0., 800., 20.])]);
    check("<details id=a open>x</details>", &[("a", [0., 0., 800., 40.])]);
    // One item next to the summary, wherever the summary stands.
    let flex = "<details open style='display:flex'><div id=p style='width:30px'>x</div><summary id=s style='width:50px'>x</summary><div id=q>x</div></details>";
    check(flex, &[("s", [0., 0., 50., 40.]), ("p", [50., 0., 30., 20.]), ("q", [50., 20., 30., 20.])]);
    // The page can give it a look, and show it although the element is closed.
    let css = |css: &str| format!("<style>::details-content {{ {css} }}</style><details id=a><summary>x</summary><p id=p style='margin:0;width:1em'>x</p></details>");
    check(&css("padding: 10px"), &[("a", [0., 0., 800., 40.])]);
    check(&css("content-visibility: visible; font-size: 2em; line-height: 30px"), &[("a", [0., 0., 800., 50.]), ("p", [0., 20., 20., 30.])]);
}

#[test]
fn white_space_trim() {
    let texts = |html: &str| -> String {
        let tree = page(html).1;
        let mut owners: Vec<_> = tree.boxes.iter().flat_map(|b| &b.lines).flat_map(|l| &l.frags).filter_map(|f| if let Frag::Text { owner, .. } = f { Some(*owner) } else { None }).collect();
        owners.dedup();
        owners.iter().filter_map(|&o| if let Kind::Text(t) = &tree.boxes[o].kind { Some(&**t) } else { None }).collect()
    };
    let css = "<style>.b { white-space-trim: discard-before } .a { white-space-trim: discard-after } .i { white-space-trim: discard-inner } pre, .r { white-space: pre-wrap; white-space-trim: none }</style>";
    for (html, want) in [
        ("a <i class=b>b c</i> d", "ab c d"),
        ("a <i class=a>b c</i> d", "a b cd"),
        ("a <i class=i> b c </i> d", "a b c d"),
        ("a <u></u><i class=b>b</i>", "ab"),
        ("a <u style='padding:1px'></u><i class=b>b</i>", "a b"),
        ("a<img src=x> <i class=b>b</i>", "ab"),
        ("a <img src=x><i class=b>b</i>", "a b"),
        ("<span class=r>a  </span><i class=b>b</i>", "a  b"),
        ("<span class=r>[<i class=i>  b \n</i>]</span>", "[b]"),
        // `white-space` resets it.
        ("a <i class=b style='white-space: normal'>b</i>", "a b"),
    ] {
        assert_eq!(texts(&format!("{css}<div>{html}</div>")), want, "{html}");
    }
    // Of a block it takes whole lines, and leaves the indentation of the text.
    for (inside, want) in [("  \n\n  a\nb  \n \n", "  a\nb  "), (" a ", " a "), ("<u> \n</u> \n a<u></u>\n", " a")] {
        let html = format!("<div style='white-space:pre;white-space-trim:discard-inner'>{inside}</div>");
        assert_eq!(texts(&html), want, "{inside:?}");
    }
}

/// What stands next to a split inline element shares lines with its first and last part, whatever the element looks like.
#[test]
fn neighbours_of_a_split_inline_element_share_its_lines() {
    for style in ["", "text-decoration:underline", "position:relative", "background:red"] {
        let html = format!("<div id=a><i id=x>AA</i><span style='{style}'>bb<div id=b>x</div>cc</span><i id=y>DD</i><span style='{style}'>ee<div id=c>x</div></span></div>");
        check(&html, &[("a", [0., 0., 800., 80.]), ("b", [0., 20., 800., 20.]), ("c", [0., 60., 800., 20.])]);
    }
    // What is placed against such an element is placed against the whole of it.
    check("<div>AA<span style='position:relative'>bb<div>x</div>cc<b id=p style='position:absolute;left:0;top:0;width:100%;height:100%'></b></span></div>", &[("p", [0., 20., 800., 20.])]);
    // They widen a box that hugs its content together, too.
    let width = |html: &str| page(&format!("<div style='float:left'>{html}</div>")).1.boxes.iter().find(|b| b.style.float != rf_css::style::Float::None).unwrap().w;
    assert_eq!(width("<i>AA</i><span>bb<div>x</div></span>"), width("<i>AA</i><span>bb</span>"));
}

#[test]
fn znaczniki_list() {
    let marks = |html: &str| page(html).1.boxes.iter().filter_map(|b| b.marker.clone()).map(|m| (m.mark, m.shift)).collect::<Vec<_>>();
    let text = |s: &str| (Mark::Text(s.into()), 0.0);
    assert_eq!(marks("<style>.a::marker{content:'-' counter(list-item)}.b::marker{content:none}</style><ol><li class=a><li>x<li class=b></ol>"), [text("-1"), text("2. ")]);
    assert_eq!(marks("<ul style='list-style-type:\"→ \"'><li>x</ul>"), [text("→ ")]);
    // Obok elementu pływającego punktor przesuwa się razem z wierszem.
    assert_eq!(marks("<div style='float:left;width:60px;height:10px'></div><ul><li>x</ul>"), [(Mark::Symbol(ListStyle::Disc), 20.0)]);
    assert_eq!(marks("<ul><li><div><div style='float:left;width:60px;height:10px'></div>x</div></ul>"), [(Mark::Symbol(ListStyle::Disc), 0.0)]);
}

#[test]
fn obraz_z_content() {
    // Obraz (200×100) zachowuje naturalny rozmiar w pseudoelemencie, a w elemencie zastępuje treść.
    check("<style>#a::before{content:url(x);width:10px;height:10px}</style><div id=a style='float:left'></div>", &[("a", [0., 0., 200., 107.])]);
    check("<div id=a style='content:url(x);width:50px'>tekst</div>", &[("a", [0., 0., 50., 25.])]);
    // Nieznany `<object>` pokazuje treść zastępczą, a blok w środku stoi w wierszu na linii bazowej.
    check("<object data=x style='vertical-align:top'><b id=a style='display:block;width:30px;height:5px'></b></object>", &[("a", [0., 0., 30., 5.])]);
}

#[test]
fn proporcje_w_szerokosci_z_tresci() {
    let icon = "<i style='display:inline-block;height:10px;aspect-ratio:3/1'></i>";
    check("<div id=a style='float:left;height:10px;aspect-ratio:3/1;padding:5px'></div>", &[("a", [0., 0., 40., 20.])]);
    check("<div id=a style='float:left;height:20px;aspect-ratio:3/1;padding:5px;box-sizing:border-box'></div>", &[("a", [0., 0., 60., 20.])]);
    check(&format!("<div id=a style='float:left'>{icon}</div><div id=b style='float:left;width:min-content'>{icon}</div>"), &[("a", [0., 0., 30., 20.]), ("b", [30., 0., 30., 20.])]);
}

/// Przesunięcie działa też na element śródliniowy i na wszystko w środku.
#[test]
fn wzglednie_w_wierszu() {
    let at = |css: &str| {
        let (_, tree) = page(&format!("<div>x<span style='{css}'>y<b>z</b><i style='display:inline-block;width:5px;height:5px'></i></span></div>"));
        let frags = tree.boxes.iter().flat_map(|b| &b.lines).flat_map(|l| &l.frags);
        frags.map(|f| match f { Frag::Text { x, y, .. } | Frag::Box { x, y, .. } => (*x, *y), Frag::Atomic(a) => (tree.boxes[*a].x, tree.boxes[*a].y) }).collect::<Vec<_>>()
    };
    let (before, after) = (at(""), at("position:relative;left:3px;top:-4px"));
    assert_eq!(before.len(), after.len());
    assert_eq!(before[0], after[0], "tekst przed elementem zostaje na miejscu");
    for (a, b) in before.iter().zip(&after).skip(1) {
        assert!((b.0 - a.0 - 3.0).abs() < 1e-3 && (b.1 - a.1 + 4.0).abs() < 1e-3, "{a:?} {b:?}");
    }
}

#[test]
fn pismo_pionowe() {
    // Bloki idą od prawej, a wiersze z góry na dół.
    check(
        "<div id=a style='writing-mode:vertical-rl;width:100px;height:80px;padding:1px 2px 3px 4px'><div id=b style='width:20px;margin-inline-start:5px'></div><div id=c style='block-size:30px;inline-size:50%'></div></div>",
        &[("a", [0., 0., 106., 84.]), ("b", [84., 6., 20., 75.]), ("c", [54., 1., 30., 40.])],
    );
    check(
        "<div style='writing-mode:sideways-lr;width:100px;height:80px'><div id=a style='width:20px;height:30px'></div><div id=b style='width:20px;height:30px;margin-inline-start:10px'></div></div>",
        &[("a", [0., 50., 20., 30.]), ("b", [20., 40., 20., 30.])],
    );
    // Pudełko pisane w poprzek otoczenia zajmuje tyle, ile jego wiersze (dwa po 20 px), i stoi dołem na linii bazowej.
    check("<div id=a style='writing-mode:vertical-lr;display:inline-block'>x<br>x</div>", &[("a", [0., 8., 40., 5.])]);
    check(
        "<div style='display:flex;writing-mode:vertical-rl;width:100px;height:90px'><div id=a style='flex:1'></div><div id=b style='flex:2;width:10px'></div></div>",
        &[("a", [0., 0., 100., 30.]), ("b", [90., 30., 10., 60.])],
    );
    // Podsiatka w poprzek bierze wiersze rodzica za swoje kolumny, a w `vertical-rl` jej bloki idą od prawej.
    for (mode, x) in [("vertical-lr", [0., 30., 50.]), ("vertical-rl", [30., 0., 30.])] {
        check(
            &format!("<div style='display:grid;grid:40px 60px / 30px 50px'><div style='grid-area:1/1/3/3;display:grid;writing-mode:{mode};grid:subgrid/subgrid'><div id=a></div><div id=b style='grid-area:2/2'></div></div></div>"),
            &[("a", [x[0], 0., 80. - x[2], 40.]), ("b", [x[1], 40., x[2], 60.])],
        );
    }
    check(
        "<div style='position:relative;width:200px;height:100px;writing-mode:vertical-rl'><p id=a style='position:absolute;inset-block-start:10px;inset-inline-end:20px;width:30px;height:40px;margin:0'></p></div>",
        &[("a", [160., 40., 30., 40.])],
    );
    check(
        "<table style='writing-mode:vertical-rl;border-spacing:0'><tr><td id=a style='padding:0;width:20px;height:30px'><td id=b style='padding:0;height:40px'><tr><td id=c style='padding:0;width:10px'></table>",
        &[("a", [10., 0., 20., 30.]), ("b", [10., 30., 20., 40.]), ("c", [0., 0., 10., 30.])],
    );
}

/// Kolumny, w których wiersz zaczyna się na dole. Wartości zgodne z Chromium.
#[test]
fn pismo_pionowe_od_prawej() {
    let page = |mode: &str, css: &str, inner: &str| format!("<div style='width:100px;height:90px;direction:rtl;writing-mode:{mode};{css}'>{inner}</div>");
    let two = "<div id=a style='width:20px;height:30px'></div><div id=b style='width:20px;height:30px;margin-inline-start:10px'></div>";
    check(&page("vertical-rl", "", two), &[("a", [80., 60., 20., 30.]), ("b", [60., 50., 20., 30.])]);
    check(&page("sideways-lr", "", two), &[("a", [0., 0., 20., 30.]), ("b", [20., 10., 20., 30.])]);
    let three = "<div id=a></div><div id=b></div><div id=c></div>";
    check(&page("vertical-rl", "display:grid;grid:40px 20px / 30px 50px", three), &[("a", [60., 60., 40., 30.]), ("b", [60., 10., 40., 50.]), ("c", [40., 60., 20., 30.])]);
    check(&page("vertical-lr", "display:flex", "<div id=a style='height:20px'></div><div id=b style='height:30px'></div>"), &[("a", [0., 70., 100., 20.]), ("b", [0., 40., 100., 30.])]);
    let floats = "<p id=a style='float:inline-start;width:30px;height:20px;margin:0'></p><p id=b style='float:inline-end;width:50px;height:20px;margin:0'></p><p id=c style='clear:inline-start;width:5px;margin:0'></p>";
    check(&page("vertical-lr", "", floats), &[("a", [0., 70., 30., 20.]), ("b", [0., 0., 50., 20.]), ("c", [30., 0., 5., 90.])]);
    check(&page("vertical-rl", "position:relative", "<p id=a style='position:absolute;inset-inline-start:5px;inset-block-start:9px;width:20px;height:40px;margin:0'></p>"), &[("a", [71., 45., 20., 40.])]);
}

#[test]
fn kierunek_pisma_strony() {
    // Tryb z `<body>` obowiązuje całe okno, więc strona zaczyna się z prawej.
    let (doc, tree) = page("<body style='writing-mode:vertical-rl'><div id=a style='width:50px'></div>");
    let node = doc.descendants(NodeId::ROOT).find(|&n| doc.attr(n, "id") == Some("a"));
    let b = tree.boxes.iter().find(|b| b.node == node).unwrap();
    assert_eq!((b.x, b.w, tree.back, tree.flow.swap), (750.0, 50.0, (true, false), true));
}

#[test]
fn cyfry_zlozone_w_kolumnie() {
    let width = |css: &str| {
        let (_, tree) = page(&format!("<div style='writing-mode:vertical-rl;font-size:20px'><span style='text-combine-upright:{css}'>2026</span></div>"));
        let frags = tree.boxes.iter().flat_map(|b| &b.lines).flat_map(|l| &l.frags);
        frags.filter_map(|f| if let Frag::Text { w, .. } = f { Some(*w) } else { None }).sum::<f32>()
    };
    // Całość zajmuje w kolumnie jeden kwadrat, a zbyt długi ciąg cyfr zostaje zwykłym tekstem.
    assert_eq!((width("all"), width("digits 4")), (20.0, 20.0));
    assert_eq!(width("digits 2"), width("none"));
}

#[test]
fn kerning_przez_granice_elementu() {
    // Szerokość pierwszego fragmentu tekstu, czyli treści `<a>`.
    let width = |html: &str| {
        let (_, tree) = page(&format!("<div style='font-size:100px'>{html}</div>"));
        tree.boxes.iter().flat_map(|b| &b.lines).flat_map(|l| &l.frags).find_map(|f| if let Frag::Text { w, .. } = f { Some(*w) } else { None }).unwrap()
    };
    // Litera przed przecinkiem przysuwa się tak samo w akapicie, w którym coś ma własny kierunek.
    let (joined, alone) = (width("<a>Odry</a>, x"), width("<a>Odry</a>"));
    assert!(joined < alone - 3.0, "{joined} {alone}");
    assert_eq!(width("<a>Odry</a>, <bdi>x</bdi>"), joined);
    // Znak sterujący na granicy rozdziela tekst, więc tam litery się nie przysuwają.
    assert_eq!(width("<a>Odry</a><bdi>,</bdi>"), alone);
}

#[test]
fn element_plywajacy_pod_wysokim_wierszem() {
    // Nie mieści się obok, więc staje pod całym wierszem, a nie pod jego domyślną wysokością.
    check(
        "<div style='width:100px;line-height:0'><i style='display:inline-block;width:80px;height:50px'></i><p id=f style='float:left;margin:0;width:50px;height:10px'></p></div>",
        &[("f", [0., 50., 50., 10.])],
    );
}

#[test]
fn miejsca_lamania() {
    let page = |css: &str, t: &str| line_texts(&format!("<p style='margin:0;font:10px/1 monospace;{css}'>{t}"));
    // Koreańskie strony proszą o łamanie tylko między wyrazami.
    assert_eq!(page("width:1px", "가나다 라마").len(), 5);
    assert_eq!(page("width:1px;word-break:keep-all", "가나다 라마").len(), 2);
    // Litery wolno rozdzielić, ale kropka trzyma się ostatniej, a akcent swojej.
    assert_eq!(page("width:18px;word-break:break-all", "aaaa."), [3, 2]);
    assert_eq!(page("width:6px;word-break:break-all", "ae\u{301}a").len(), 3);
    assert_eq!(page("width:6px;line-break:anywhere", "a.b").len(), 3);
    // Każda zachowana spacja może zacząć nowy wiersz.
    assert_eq!(page("width:12px;white-space:break-spaces", "a    b").len(), 3);
    // Mała kana zaczyna wiersz tylko poza trybem `strict`.
    assert_eq!(page("width:1px;line-break:strict", "ああっあ"), [1, 2, 1]);
}

#[test]
fn odstep_na_koncu_wiersza() {
    let block = |css: &str, text: &str| format!("<div id=a style='float:left;font:10px/1 monospace;{css}'>{text}</div>");
    // Zwykła spacja znika, a zachowana zajmuje miejsce.
    check(&block("", "aa  "), &[("a", [0., 0., 12., 10.])]);
    check(&block("white-space:pre-wrap", "aa  "), &[("a", [0., 0., 24., 10.])]);
    // Zawijanie nie zostawia spacji na początku następnego wiersza, a nadmiar niczego nie poszerza.
    check(&block("white-space:pre-wrap;width:min-content", "aa   aa"), &[("a", [0., 0., 12., 20.])]);
    assert_eq!(line_texts(&block("white-space:pre-wrap;width:18px", "aa    ")).len(), 1);
}

#[test]
fn komorka_przez_kilka_kolumn() {
    // Liczby zmierzone w Chromium. Nadmiar bierze kolumna 100%, a nie sąsiednia z 1%.
    let table = |a: &str, b: &str| format!("<table style='border-spacing:0'><td colspan=2 style='padding:0'><div style='width:400px'>x</div><tr><td id=a style='padding:0;{a}'><div style='width:50px'>a</div><td id=b style='padding:0;{b}'>b</table>");
    check(&table("width:1%", "width:100%"), &[("a", [0., 20., 50., 20.]), ("b", [50., 20., 750., 20.])]);
    check(&table("width:50px", ""), &[("a", [0., 20., 50., 20.]), ("b", [50., 20., 350., 20.])]);
}

#[test]
fn linia_bazowa_wiersza_z_wyrownanym_obrazkiem() {
    // Element flex z obrazkiem na środku wiersza ma linię bazową tekstu, a nie dolną krawędź obrazka. Liczby z Chromium.
    check(
        "<div id=a style='font-size:12px;line-height:24px'><span style='display:inline-flex;align-items:center;height:44px;font-size:16px;line-height:32px'><b><img width=88 height=31 style='vertical-align:middle;width:88px;height:31px'></b></span></div>",
        &[("a", [0., 0., 800., 44.])],
    );
}

#[test]
fn overflow_strony_nie_zamyka_marginesow() {
    check("<style>body{overflow:hidden;margin:8px}</style><p id=p style='margin:20px 0;height:10px'></p>", &[("p", [8., 20., 784., 10.])]);
    check("<style>html{overflow:auto}body{overflow:hidden;margin:8px}</style><p id=p style='margin:20px 0;height:10px'></p>", &[("p", [8., 28., 784., 10.])]);
}

#[test]
fn ruby() {
    // Liczby zmierzone w Chromium: dopisek stoi na ramce em podstawy i podnosi wiersz tylko o tyle, ile brakuje miejsca.
    let pair = "<ruby>ab<rt id=t>gg</rt></ruby>";
    let html = |s: &str| format!("<body style='font:20px/20px Arial'>{s}");
    check(&html(&format!("<p id=a style='margin:0'>{pair}")), &[("a", [0., 0., 800., 29.]), ("t", [0., -1., 22.25, 11.])]);
    check(&html(&format!("<p id=a style='margin:0'>x<br>{pair}<br>x")), &[("a", [0., 0., 800., 69.])]);
    // Szeroka interlinia i margines mieszczą dopisek bez ruszania wierszy.
    check(&html(&format!("<p id=a style='margin:0;line-height:40px'>x<br><span style='line-height:20px'>{pair}</span>")), &[("a", [0., 0., 800., 80.])]);
    check(&html(&format!("<p style='margin:0'>x<p id=a style='margin:30px 0'>{pair}")), &[("a", [0., 50., 800., 20.])]);
    check(&html(&format!("<p id=a style='margin:0;ruby-position:under'>x<br>{pair}")), &[("a", [0., 0., 800., 51.])]);
    check(&html("<p id=a style='margin:0;text-emphasis:circle'>ab<br>cd"), &[("a", [0., 0., 800., 58.])]);
}

#[test]
fn kierunek_za_zlamaniem() {
    // `unicode-bidi` obowiązuje też za `<br>`, więc pierwsza litera drugiego wiersza stoi z prawej.
    let (_, tree) = page("<div style='direction:rtl;unicode-bidi:bidi-override;font:20px Arial'>ab<br>ab</div>");
    let first = |l: &rf_layout::Line| l.frags.iter().find_map(|f| if let Frag::Text { runs, .. } = f { runs[0].glyphs.first().map(|g| g.cluster % 3) } else { None });
    let rows: Vec<_> = tree.boxes.iter().flat_map(|b| &b.lines).map(first).collect();
    assert_eq!(rows, [Some(1), Some(1)]);
}

#[test]
fn linie_w_odstepach() {
    let rules = |html: &str| {
        let (_, tree) = page(html);
        let mut v: Vec<_> = tree.rules.values().flatten().map(|r| [r.x, r.y, r.w, r.h].map(|v| v.round() as i32)).collect();
        v.sort_unstable();
        v
    };
    let grid = |css: &str, items: &str| rules(&format!("<div style='display:grid;width:110px;grid-template:50px 50px/50px 50px;gap:10px;column-rule:4px solid;{css}'>{items}</div>"));
    let four = "<p></p>".repeat(4);
    assert_eq!(grid("", &four), [[53, 0, 4, 110]]);
    assert_eq!(grid("rule-break:intersection", &four), [[53, 0, 4, 50], [53, 60, 4, 50]]);
    // Element na obie kolumny przerywa linię.
    assert_eq!(grid("", "<p></p><p></p><p style='grid-column:1/3'></p>"), [[53, 0, 4, 50]]);
    assert_eq!(grid("rule-visibility-items:between", "<p></p>"), [[0; 4]; 0]);
    let flex = "<div style='display:flex;flex-wrap:wrap;width:110px;gap:10px;row-rule:2px solid'><p style='width:50px;height:20px;margin:0'></p><p style='width:50px;margin:0'></p><p style='width:60px;height:20px;margin:0'></p></div>";
    assert_eq!(rules(flex), [[0, 24, 110, 2]]);
}

#[test]
fn kotwice() {
    let html = |css: &str| format!("<div style='position:absolute;left:100px;top:50px;width:40px;height:20px;anchor-name:--a'></div><div id=a style='position:absolute;position-anchor:--a;width:10px;height:10px;{css}'></div>");
    check(&html("left:anchor(right);top:anchor(bottom)"), &[("a", [140., 70., 10., 10.])]);
    check(&html("position-area:bottom center"), &[("a", [115., 70., 10., 10.])]);
    check(&html("left:0;top:0;width:anchor-size(width)"), &[("a", [0., 0., 40., 10.])]);
    // Nad kotwicą się nie mieści, więc przechodzi pod nią.
    check(&html("position-area:top center;height:60px;position-try:flip-block"), &[("a", [115., 70., 10., 60.])]);
}

#[test]
fn uciete_wiersze_i_text_box() {
    check("<div id=a style='line-clamp:2'>a<br>b<br>c</div><div id=b>x</div>", &[("a", [0., 0., 800., 40.]), ("b", [0., 40., 800., 20.])]);
    // Arial ma wersaliki na 0,716 em: przy 10 px zostaje ich wysokość.
    check("<div id=a style='text-box:trim-both cap alphabetic'>x</div>", &[("a", [0., 0., 800., 7.])]);
    check("<style>#a::first-line{line-height:50px}</style><div id=a>a<br>b</div>", &[("a", [0., 0., 800., 70.])]);
}

#[test]
fn wysokosc_wierszy_tabeli() {
    let table = |a: &str, b: &str| format!("<table style='height:200px;border-spacing:0'><tr id=a style='{a}'><td style='padding:0'>x<tr id=b style='{b}'><td style='padding:0'>x</table>");
    let rows = |a: &str, b: &str, h: f32| check(&table(a, b), &[("a", [0., 0., 5., h]), ("b", [0., h, 5., 200. - h])]);
    rows("", "", 100.);
    // Wolne miejsce biorą najpierw wiersze bez podanej wysokości.
    rows("height:30px", "", 30.);
}

#[test]
fn siatka_statycznie_i_procenty() {
    // Element pozycjonowany bez współrzędnych stoi w swoim obszarze siatki.
    check(
        "<div style='display:grid;position:relative;width:200px;height:100px;justify-items:end;align-items:end'><div id=a style='position:absolute;width:10px;height:10px'></div></div>",
        &[("a", [190., 90., 10., 10.])],
    );
    // Procent wysokości w wierszu z treści nie zależy od kontenera.
    check(
        "<div style='display:grid;height:10px;width:100px;align-content:start'><div id=a style='writing-mode:vertical-lr;max-height:100%'><p style='margin:0;width:20px;height:30px'></p></div></div>",
        &[("a", [0., 0., 100., 30.])],
    );
}

#[test]
fn tabele_z_podpisem_i_kolumny() {
    // Podpis stoi nad siatką tabeli i nie liczy się do `min-height`, które rozciąga wiersze.
    check(
        "<table id=t style='border-spacing:0;min-height:100px'><caption id=c>x</caption><tr id=r><td style='padding:0;width:50px'>x</table>",
        &[("t", [0., 20., 50., 100.]), ("c", [0., 0., 50., 20.]), ("r", [0., 20., 50., 100.])],
    );
}

#[test]
fn starszy_flex_i_strona_bez_doctype() {
    check(
        "<div style='display:-webkit-box;width:300px'><div id=a style='-webkit-box-flex:1'></div><div id=b style='-webkit-box-flex:2;height:10px'></div></div>",
        &[("a", [0., 0., 100., 10.]), ("b", [100., 0., 200., 10.])],
    );
    // Bez doctype `body` wypełnia okno, a procent wysokości przechodzi przez pudełka bez wysokości.
    check_page("<div><div id=a style='height:50%'></div></div>", &[("a", [0., 0., 800., 300.])]);
}

#[test]
fn punkty_listy_w_wierszu() {
    // Punkt `inline flow-root` stoi w wierszu, a znacznik obok niego nie zajmuje miejsca.
    check(
        "<style>i{display:inline flow-root list-item;width:30px;height:10px}</style><div style='font-size:0;line-height:0'><i id=a></i><i id=b></i></div>",
        &[("a", [0., 0., 30., 10.]), ("b", [30., 0., 30., 10.])],
    );
    // Punkt listy z `::before` dostaje znacznik, a zwykły `::before` nie.
    let (_, tree) = page("<style>p::before{content:'x';display:list-item}b::before{content:'y'}</style><p></p><b></b>");
    assert_eq!(tree.boxes.iter().filter(|b| b.marker.is_some()).count(), 1);
}

#[test]
fn kurczenie_wazy_sama_trescia() {
    // Dopełnienie nie liczy się do wagi przy `flex-shrink`. Wynik jak w Chrome.
    check(
        "<div style='display:flex;width:500px'><div id=a style='width:300px;padding:0 50px'></div><div id=b style='width:300px'></div></div>",
        &[("a", [0., 0., 300., 0.]), ("b", [300., 0., 200., 0.])],
    );
}

#[test]
fn elementy_plywajace_jeden_pod_drugim_mimo_ulamkow() {
    // Suma ułamków nie może przesunąć kolejnego elementu obok poprzedniego.
    let row = "<div style='float:left;clear:none;width:50px;height:33.16px' class=f></div><div style='height:33.16px;margin-bottom:4px'></div>";
    let html = format!("<div style='width:400px;padding-top:14.4px'>{}{}</div>", row.repeat(40), "<div id=a style='float:left;width:50px;height:33.16px'></div>");
    let y = 14.4 + 40. * 37.16;
    check(&html, &[("a", [0., y, 50., 33.16])]);
}

#[test]
fn siatka_po_tresci_nie_rozpycha_sie_elementem_z_min_width() {
    // Ścieżka `auto` bierze najmniejszy wkład elementu, a ten przy `min-width: 0` albo `overflow: hidden` jest zerowy. Jak w Chrome.
    let long = "<div style='width:900px'></div>";
    let html = format!(
        "<div style='display:grid;grid-template-columns:1fr 100px;width:600px'><div id=a style='display:grid;grid-template-columns:repeat(2,50%)'><div id=b style='min-width:0'>{long}</div><div style='overflow:hidden'>{long}</div></div></div>"
    );
    check(&html, &[("a", [0., 0., 500., 0.]), ("b", [0., 0., 250., 0.])]);
}

#[test]
fn kontrolka_blokowa_obejmuje_tresc() {
    check(
        "<div style='width:400px'><button id=a style='display:block;padding:0;border:0'><div style='width:30px;height:10px'></div></button><button id=b style='display:flex;padding:0;border:0;width:100%'></button></div>",
        &[("a", [0., 0., 30., 10.]), ("b", [0., 10., 400., 0.])],
    );
}

#[test]
fn proporcja_przy_nieznanym_procencie_wysokosci() {
    // Dosłowne `auto` rośnie z treścią, a procent nieznanej wysokości zostaje przy proporcji. Jak w Chrome.
    let inner = "<div style='width:10px;height:300px'></div>";
    for flow in ["display:block", "display:flex;flex-direction:column", "display:grid"] {
        let boxed = |h: &str| format!("<div style='width:300px;{flow}'><div id=a style='width:100%;height:{h};aspect-ratio:2'>{inner}</div></div>");
        check(&boxed("100%"), &[("a", [0., 0., 300., 150.])]);
    }
    check(&format!("<div style='width:300px'><div id=a style='aspect-ratio:2'>{inner}</div></div>"), &[("a", [0., 0., 300., 300.])]);
}

#[test]
fn procent_wysokosci_w_wierszu_siatki_daje_szerokosc_kolumny() {
    // Wiersz ma 100 px, więc proporcja daje elementowi 200 px, a reszta kolumn dzieli się tym, co zostało.
    check(
        "<div style='display:grid;grid-template:100px / 1fr 1fr 1fr;width:300px'><div><div id=a style='height:100%;aspect-ratio:2'></div></div><div id=b></div></div>",
        &[("a", [0., 0., 200., 100.]), ("b", [200., 0., 50., 100.])],
    );
}

#[test]
fn wiersz_pola_tekstowego_nie_nizszy_niz_normal() {
    let field = |lh: &str| format!("<input id=a style='display:block;font:16px Arial;padding:0;border:0;width:100px;line-height:{lh}'>");
    check(&field("1"), &[("a", [0., 0., 100., 18.])]);
    check(&field("3"), &[("a", [0., 0., 100., 48.])]);
}

/// Bootstrap gives fields a line as tall as the whole box, on top of the padding. The text stays in the middle, as in Chrome.
#[test]
fn a_tall_line_sticks_out_of_a_field_evenly() {
    let text = |css: &str| {
        let (_, t) = page(&format!("<input value=a style='display:block;font:16px Arial;border:0;width:100px;box-sizing:border-box;{css}'>"));
        t.boxes.iter().flat_map(|b| &b.lines).flat_map(|l| &l.frags).find_map(|f| if let Frag::Text { y, .. } = f { Some(*y) } else { None }).unwrap()
    };
    let middle = text("height:45px;line-height:45px;padding:0");
    assert_eq!(text("height:45px;line-height:45px;padding:6px"), middle);
    assert_eq!(text("height:45px;line-height:145px;padding:0"), middle);
}

/// The old `-webkit-line-clamp` cuts letters off the line that is full anyway, the new one breaks the line before a whole word.
#[test]
fn the_ellipsis_of_a_clamped_line() {
    let second = |css: &str| line_texts(&format!("<div style='width:60px;overflow:hidden;{css}'>aaaaaaaaaa aaa bbbbbb aaaaaaaaaa</div>"))[1];
    let old = second("display:-webkit-box;-webkit-box-orient:vertical;-webkit-line-clamp:2");
    assert_eq!(second("line-clamp:2"), "aaa…".chars().count());
    assert_eq!(old, "aaa bbbbb…".chars().count());
}

#[test]
fn a_least_width_of_fit_content_does_not_push_a_flexible_column() {
    // Pictures that follow the column can shrink, so only `max-content` holds the column at their natural 200 px.
    let grid = |least: &str| format!("<div style='display:grid;grid-template-columns:1fr 1fr 1fr;width:300px'><div id=a style='min-width:{least}'><img style='width:100%;display:block'></div><div id=b></div></div>");
    check(&grid("fit-content"), &[("a", [0., 0., 100., 50.]), ("b", [100., 0., 100., 50.])]);
    check(&grid("max-content"), &[("a", [0., 0., 200., 100.]), ("b", [200., 0., 50., 100.])]);
}

#[test]
fn a_tall_button_centres_blocks_too() {
    let of = |css: &str| format!("<div style='display:flex;height:60px'><button id=b style='border:0;padding:0;width:32px;{css}'><i id=i style='display:block;height:20px'></i></button></div>");
    check(&of("display:block"), &[("b", [0., 0., 32., 60.]), ("i", [0., 20., 32., 20.])]);
    check(&of("display:flex;flex-direction:column"), &[("i", [0., 0., 32., 20.])]);
}

#[test]
fn pretty_leaves_a_longer_last_line_alone() {
    // The first line is shorter than the second, which fits as it is.
    let lines = |css: &str| line_texts(&format!("<div style='width:200px;{css}'>aaaaaaaa bbbbbbbbbbbbbbbbbb cccc</div>"));
    assert_eq!(lines("text-wrap:pretty"), lines(""));
}

/// Measured in Chromium: beside a rigid neighbour a field with a width in percent gives way,
/// a button, an image and a field without a percentage do not.
#[test]
fn a_field_in_percent_shrinks_in_a_flex_row() {
    let row = |x: &str, w: f32| {
        let html = format!("<div style='display:flex;align-items:flex-start;width:200px'>{x}<b id=b style='flex:none;width:100px'></b></div>");
        check(&html, &[("b", [w, 0., 100., 0.])]);
    };
    let full = "style='box-sizing:border-box;width:100%;margin:0'";
    row(&format!("<input {full}>"), 100.);
    row(&format!("<select {full}><option>aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa</select>"), 100.);
    row(&format!("<input type=range {full}>"), 100.);
    row(&format!("<img {full}>"), 200.);
    row("<input style='box-sizing:border-box;width:170px;margin:0'>", 170.);
}

/// Measured in Chromium: the parts of a slider that the page styles are boxes, the handle stays in the middle of the row.
#[test]
fn a_styled_slider_has_a_track_and_a_handle() {
    let parts = |html: &str| {
        let (_, tree) = page(html);
        let id = tree.boxes.iter().position(|b| matches!(b.widget, rf_layout::Widget::Range { .. })).unwrap();
        let of = |i: usize| { let b = &tree.boxes[i]; [b.x, b.y, b.w, b.h] };
        (of(id), tree.slider_thumb(id).map(of))
    };
    let css = "<style>input{appearance:none;margin:0;width:200px;display:block}input::-webkit-slider-thumb{appearance:none;width:20px;height:20px;border:2px solid}</style>";
    assert_eq!(parts(&format!("{css}<input type=range value=25>")), ([0., 0., 200., 20.], Some([45., 0., 20., 20.])));
    assert_eq!(parts(&format!("{css}<input type=range value=100 style='height:4px;margin-top:20px'>")), ([0., 20., 200., 4.], Some([180., 12., 20., 20.])));
    assert_eq!(parts(&format!("{css}<input type=range value=25 dir=rtl>")).1, Some([135., 0., 20., 20.]));
    let track = "<style>input::-webkit-slider-runnable-track{height:6px;padding:0 10px}input::-webkit-slider-thumb{margin-top:-7px}</style>";
    assert_eq!(parts(&format!("{css}{track}<input type=range value=50 style='height:30px'>")), ([0., 0., 200., 30.], Some([90., 5., 20., 20.])));
    // Without `appearance: none` on the handle, or on the slider itself, the browser draws it.
    assert_eq!(parts("<style>input::-webkit-slider-thumb{appearance:none;width:50px}</style><input type=range>").1, None);
    assert_eq!(parts("<style>input::-webkit-slider-thumb{width:50px}</style><input type=range>").1, None);
}

/// Measured in Chromium: the inner margins of a list go away with its native look, and the padding of the page adds to them.
#[test]
fn inner_margins_of_a_list() {
    let width = |style: &str| {
        let (_, tree) = page(&format!("<select style='font:10px/20px Arial;border:0;{style}'><option>x</select>"));
        let b = tree.boxes.iter().find(|b| b.widget == rf_layout::Widget::Select).unwrap();
        (b.w - 5.0, [b.padding.top, b.padding.right, b.padding.bottom, b.padding.left])
    };
    assert_eq!(width(""), (20.0, [1., 16., 1., 4.]));
    assert_eq!(width("padding:3px 8px"), (36.0, [4., 24., 4., 12.]));
    assert_eq!(width("direction:rtl"), (20.0, [1., 4., 1., 16.]));
    assert_eq!(width("appearance:none"), (0.0, [0.; 4]));
}

/// Pages with `input { display: block }` don't mean the hidden ones. The specification has `!important` there.
#[test]
fn hidden_inputs_stay_hidden() {
    check("<style>input,noscript{display:block;height:50px}</style><input type=hidden><input type=HIDDEN style='display:flex'><noscript>x</noscript><p id=a style='margin:0;height:10px'>", &[("a", [0., 0., 800., 10.])]);
}

/// Without a box there is nothing left of what is replaced or of a control, while other elements leave their content.
#[test]
fn contents_of_replaced_elements() {
    for tag in ["img", "input", "canvas", "svg", "select", "textarea", "progress"] {
        check(&format!("<{tag} style='display:contents;counter-reset:n 4'></{tag}><p id=a style='margin:0;height:10px'>"), &[("a", [0., 0., 800., 10.])]);
    }
    check("<br style='display:contents'><p id=a style='margin:0;height:10px'>", &[("a", [0., 0., 800., 10.])]);
    check("<div style='display:contents'>x</div><p id=a style='margin:0;height:10px'>", &[("a", [0., 20., 800., 10.])]);
}
