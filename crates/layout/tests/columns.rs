//! Kolumny i dzielenie treści między nie. Wartości wyliczone ze specyfikacji, okno 800x600.

use rf_css::{Cascade, Sheet, State};
use rf_dom::NodeId;
use rf_layout::{Kind, Natural, Piece, Tree, layout};
use rf_text::Fonts;
use std::rc::Rc;

/// Kontener 320x100 z trzema kolumnami po 100 pikseli i odstępem 10.
const THREE: &str = "columns:3;column-gap:10px;width:320px;height:100px;column-fill:auto";

fn page(html: &str) -> (rf_dom::Document, Tree) {
    thread_local!(static FONTS: Fonts = Fonts::system());
    let doc = rf_html::parse(&format!("<!doctype html><body>{html}"));
    let sheet = Rc::new(Sheet::parse("body{margin:0;font:10px/20px Arial} p{margin:0}".to_string()));
    let mut cascade = Cascade::new(vec![sheet], (800.0, 600.0), doc.quirks);
    let natural = |_: NodeId, _: Option<&str>| None::<Natural>;
    let tree = FONTS.with(|f| layout(&doc, &mut cascade, &State::default(), f, &natural, &|_, _, _| None, &|_| (0.0, 0.0), None)).unwrap();
    (doc, tree)
}

/// Części elementu jako `[x, y, wysokość]` w układzie strony.
fn parts(html: &str, id: &str) -> Vec<[f32; 3]> {
    let (doc, tree) = page(html);
    let node = doc.descendants(NodeId::ROOT).find(|&n| doc.attr(n, "id") == Some(id));
    let i = tree.boxes.iter().position(|b| b.node == node && !matches!(b.kind, Kind::Text(_))).unwrap();
    let b = &tree.boxes[i];
    match tree.pieces.get(&i) {
        Some(p) => p.iter().map(|p: &Piece| [b.x + p.x, b.y + p.y, p.h]).collect(),
        None => vec![[b.x, b.y, b.h]],
    }
}

#[track_caller]
fn check(html: &str, id: &str, want: &[[f32; 3]]) {
    let got = parts(html, id);
    let same = got.len() == want.len() && got.iter().flatten().zip(want.iter().flatten()).all(|(a, b)| (a - b).abs() < 0.6);
    assert!(same, "#{id}: jest {got:?}, ma być {want:?}\n{html}");
}

#[test]
fn strona_bez_kolumn_niczego_nie_zapisuje() {
    let (_, tree) = page("<div style='break-after:column'>a</div><p>b");
    assert!(tree.pieces.is_empty() && tree.ports.is_empty() && tree.columns.is_empty());
}

#[test]
fn pudelko_przechodzi_do_nastepnej_kolumny() {
    let html = format!("<div style='{THREE}'><div id=a style='height:250px'></div></div>");
    check(&html, "a", &[[0., 0., 100.], [110., 0., 100.], [220., 0., 50.]]);
    // Krawędzie domyślnie zostają po jednej stronie cięcia, a `clone` powtarza je w każdej części.
    let edged = |css: &str| format!("<div style='{THREE}'><div id=a style='border:10px solid;height:130px;{css}'></div></div>");
    check(&edged(""), "a", &[[0., 0., 100.], [110., 0., 50.]]);
    check(&edged("box-decoration-break:clone"), "a", &[[0., 0., 100.], [110., 0., 70.]]);
}

#[test]
fn wyrownanie_kolumn() {
    let html = |css: &str| format!("<div id=c style='columns:2;column-gap:0;width:200px;{css}'><p>1<p>2<p>3<p id=d>4</div>");
    check(&html(""), "c", &[[0., 0., 40.]]);
    check(&html(""), "d", &[[100., 20., 20.]]);
    check(&html("height:60px"), "d", &[[100., 20., 20.]]);
    check(&html("height:60px;column-fill:auto"), "d", &[[100., 0., 20.]]);
    // Za niska jest każda wysokość, przy której coś wystaje, więc najwyższy niepodzielny element wyznacza kolumnę.
    check("<div id=c style='columns:3;width:300px'><div style='height:70px;break-inside:avoid'></div><p>1<p>2</div>", "c", &[[0., 0., 70.]]);
}

#[test]
fn wymuszone_i_unikane_przerwy() {
    let html = |a: &str, b: &str| format!("<div style='{THREE}'><p>1<p style='{a}'>2<p id=x style='{b}'>3</div>");
    check(&html("", ""), "x", &[[0., 40., 20.]]);
    check(&html("", "break-before:column"), "x", &[[110., 0., 20.]]);
    check(&html("break-after:column", ""), "x", &[[110., 0., 20.]]);
    check(&html("height:70px", "break-inside:avoid;height:30px"), "x", &[[110., 0., 30.]]);
    // Zakaz przerwy ciągnie za sobą poprzednie pudełko.
    let avoid = format!("<div style='{THREE}'><p>1<p style='height:60px'>2<p id=x>3<p style='height:30px;break-before:avoid;break-inside:avoid'>4</div>");
    check(&avoid, "x", &[[110., 0., 20.]]);
}

#[test]
fn wdowy_i_sieroty() {
    let html = |css: &str| format!("<div style='{THREE}'><div style='height:60px'></div><p id=x style='{css}'>1<br>2<br>3</div>");
    // Zostają dwa wiersze, ale w następnej kolumnie stałby tylko jeden.
    check(&html("widows:1"), "x", &[[0., 60., 40.], [110., 0., 20.]]);
    check(&html(""), "x", &[[110., 0., 60.]]);
    check(&html("orphans:1"), "x", &[[0., 60., 40.], [110., 0., 40.]]);
}

#[test]
fn element_na_cala_szerokosc() {
    let html = "<div id=c style='columns:2;column-gap:0;width:200px'><p>1<p>2<h1 id=h style='column-span:all;margin:5px 0;font:10px/20px Arial'>h</h1><p id=x>3<p id=y>4</div>";
    check(html, "h", &[[0., 25., 20.]]);
    check(html, "x", &[[0., 50., 20.]]);
    check(html, "y", &[[100., 50., 20.]]);
    check(html, "c", &[[0., 0., 70.]]);
}

#[test]
fn kolumny_w_kolumnach() {
    let html = format!("<div style='{THREE}'><div id=c style='columns:2;column-gap:0'><div id=a style='height:300px'></div></div></div>");
    check(&html, "a", &[[0., 0., 100.], [50., 0., 100.], [110., 0., 50.], [160., 0., 50.]]);
    check(&html, "c", &[[0., 0., 100.], [110., 0., 50.]]);
}

#[test]
fn elementy_wyjete_z_przeplywu() {
    // `top` liczy się wzdłuż treści, więc trafia do drugiej kolumny.
    let html = format!("<div style='{THREE}'><div style='position:relative;height:250px'><i id=x style='position:absolute;top:120px;left:5px;width:10px;height:10px'></i></div></div>");
    check(&html, "x", &[[115., 20., 10.]]);
    // Obszar odniesienia poza kolumnami: element nie bierze udziału w dzieleniu.
    let html = format!("<div style='position:relative;{THREE}'><div style='height:150px'></div><i id=x style='position:absolute;top:0;right:0;width:10px;height:150px'></i></div>");
    check(&html, "x", &[[310., 0., 150.]]);
    let html = format!("<div style='{THREE}'><div style='height:90px'></div><b id=x style='float:left;width:10px;height:40px'></b></div>");
    check(&html, "x", &[[0., 90., 10.], [110., 0., 30.]]);
}

#[test]
fn liczba_i_szerokosc_kolumn() {
    let x = |css: &str| parts(&format!("<div style='width:320px;column-gap:10px;height:20px;column-fill:auto;{css}'><p>1<p id=x>2</div>"), "x")[0][0];
    assert_eq!(x("column-width:100px"), 110.);
    assert_eq!(x("columns:100px 2"), 165.);
    assert_eq!(x("columns:2 100px"), 165.);
    // Kolumny szersze niż kontener zwężają się do niego, a następna wystaje w bok.
    assert_eq!(x("column-width:900px"), 330.);
}

#[test]
fn siatka_flex_i_tabela_dziela_sie_tak_samo() {
    for wrap in ["display:grid;grid-template-columns:1fr 1fr", "display:flex"] {
        let html = format!("<div style='{THREE}'><div style='{wrap}'><div id=a style='flex:1;height:150px'></div><div id=b style='flex:1;height:40px'></div></div></div>");
        check(&html, "a", &[[0., 0., 100.], [110., 0., 50.]]);
        assert_eq!(parts(&html, "b")[0][..2], [50., 0.]);
    }
    let html = format!("<div style='{THREE}'><table style='border-spacing:0'><tr><td style='padding:0;height:60px'>1<tr><td id=x style='padding:0;height:60px'>2</table></div>");
    check(&html, "x", &[[0., 60., 40.], [110., 0., 20.]]);
}

/// The outer container has more columns than it wants, and the inner one always finds a reason to be taller. The layout used
/// to go on for ever. The numbers are Chromium's.
#[test]
fn forced_breaks_around_columns_in_columns() {
    let html = "<div id=o style='columns:2;column-gap:0;width:200px;line-height:15px'><p>a<p style='break-before:column'>b<div id=i style='break-before:column;columns:2;column-gap:0'>one<br>two<br>three<br>four</div></div>";
    check(html, "o", &[[0., 0., 30.]]);
    check(html, "i", &[[200., 0., 30.]]);
}

/// A button in one piece has columns of its own, and those of the list before it stay.
#[test]
fn columns_in_a_button_after_other_columns() {
    let html = "<div style='columns:2;column-gap:0;width:200px;line-height:10px'><div style='columns:2;column-gap:0'><p id=a>a<p id=b>b</div><button style='columns:2;height:4px;padding:0;border:0'></button></div>";
    check(html, "a", &[[0., 0., 10.]]);
    check(html, "b", &[[50., 0., 10.]]);
}

/// An inline box isn't transformed. Looking for its place in the columns used to end the program.
#[test]
fn positioned_in_a_transformed_inline_box() {
    let html = "<div style='columns:2'>some words <b style='position:relative;transform:translate(3px)'>a<i id=x style='position:absolute;width:10px;height:10px'></i></b></div>";
    assert_eq!(parts(html, "x").len(), 1);
}

/// Three containers of columns in each other. At some height nothing gets to the last row of the innermost one, so making that row
/// higher helps nobody. The height is Chromium's.
#[test]
fn a_row_of_columns_that_nothing_gets_to() {
    let html = "<div id=a style='columns:2;width:384px;font:10px/15px Arial'><div>before</div><div style='columns:2'>a<div><img width=60 height=30> yab cd ef gh ij kl mn op qr st uv wx yz</div>\
        <fieldset style='columns:2;margin:0 2px;padding:3.5px 7.5px 6.25px;border:2px solid'>x <div>y</div><img width=20 height=30 style='height:70px'>ab cd ef gh ij kl mn op qr st uv wx yz</fieldset> y</div>x</div>";
    check(html, "a", &[[0., 0., 89.]]);
}
