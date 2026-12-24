//! Po przeliczeniu fragmentu strona musi wyglądać tak samo jak po ułożeniu jej od nowa.

use rf_css::{Cascade, Sheet, State};
use rf_dom::{Document, NodeId};
use rf_layout::{Change, Frag, Kind, Tree, Update, layout, relayout, restyle};
use rf_text::Fonts;
use std::rc::Rc;

fn by_id(doc: &Document, id: &str) -> NodeId {
    doc.descendants(NodeId::ROOT).find(|&n| doc.attr(n, "id") == Some(id)).unwrap()
}

/// Położenia i kolory pudełek w kolejności drzewa.
fn picture(t: &Tree) -> Vec<String> {
    fn walk(t: &Tree, id: usize, out: &mut Vec<String>) {
        let b = &t.boxes[id];
        let r = |v: f32| (v * 10.0).round() / 10.0;
        let place = if matches!(b.kind, Kind::Text(_) | Kind::Inline | Kind::Break) { String::new() } else { format!("{} {} {} {}", r(b.x), r(b.y), r(b.w), r(b.h)) };
        out.push(format!("{:?} {place} {:?} {:?}", b.kind, b.style.color, b.widget));
        for f in b.lines.iter().flat_map(|l| &l.frags) {
            match f {
                Frag::Text { x, y, w, .. } => out.push(format!("tekst {} {} {}", r(*x), r(*y), r(*w))),
                Frag::Box { x, y, w, h, .. } => out.push(format!("część {} {} {} {}", r(*x), r(*y), r(*w), r(*h))),
                Frag::Atomic(a) => assert!(b.children.contains(a) || !b.children.is_empty(), "część wskazuje na odcięte pudełko"),
            }
        }
        for p in t.pieces.get(&id).into_iter().flatten() {
            out.push(format!("kawałek {} {} {} {} {} {:?}", r(p.x), r(p.y), r(p.w), r(p.h), r(p.skip.1), p.lines));
        }
        for r in t.rules.get(&id).into_iter().flatten() {
            out.push(format!("linia {} {} {} {} {:?}", r.x, r.y, r.w, r.h, r.color));
        }
        out.push(format!("znak {:?}", b.marker));
        b.children.iter().for_each(|&c| walk(t, c, out));
    }
    let mut out = Vec::new();
    walk(t, t.root, &mut out);
    out
}

/// Najeżdża na `#x`. Zwraca rodzaj zmiany i czy obyło się bez układania całej strony.
#[track_caller]
fn hover(css: &str, body: &str) -> (Vec<Change>, bool) {
    thread_local!(static FONTS: Fonts = Fonts::system());
    let doc = rf_html::parse(&format!("<!doctype html><body>{body}"));
    let css = format!("body{{margin:0;font:10px/20px Arial}} {css}");
    let cascade = || {
        let mut c = Cascade::new(vec![Rc::new(Sheet::parse(css.clone()))], (800.0, 600.0), doc.quirks);
        c.measure = Some(Rc::new(|s| FONTS.with(|f| rf_layout::font_units(f, s))));
        c
    };
    let natural = |_: NodeId, _: Option<&str>| None;
    let (x, off) = (by_id(&doc, "x"), State::default());
    let on = State { hover: Some(x), ..off };
    FONTS.with(|fonts| {
        let mut c = cascade();
        let mut tree = layout(&doc, &mut c, &off, fonts, &natural, &|_, _, _| None, &|_| (0.0, 0.0)).unwrap();
        let mut last = (vec![], true);
        // Tam i z powrotem, bo druga zmiana trafia już na podmienione pudełka.
        for (from, to) in [(off, on), (on, off), (off, on)] {
            let touched: Vec<NodeId> = [x].into_iter().chain(doc.ancestors(x)).collect();
            let (a, b) = (c.dynamic_hits(rf_css::selector::stir::HOVER, &doc, &touched, &from), c.dynamic_hits(rf_css::selector::stir::HOVER, &doc, &touched, &to));
            let nodes: Vec<NodeId> = a.iter().filter(|h| !b.contains(h)).chain(b.iter().filter(|h| !a.contains(h))).map(|h| h.2).collect();
            let mut u = Update { doc: &doc, cascade: &mut c, state: &to, fonts, natural: &natural, outline: &|_, _, _| None, painted: Vec::new() };
            let changes = restyle(&mut tree, &mut u, &nodes);
            let local = changes.iter().all(|ch| if let Change::Layout(n) = ch { relayout(&mut tree, &mut u, *n) } else { true });
            let fresh = layout(&doc, &mut cascade(), &to, fonts, &natural, &|_, _, _| None, &|_| (0.0, 0.0)).unwrap();
            if !local {
                tree = fresh;
            } else {
                let (a, b) = (picture(&tree), picture(&fresh));
                assert_eq!(a.len(), b.len(), "{changes:?} {nodes:?}\n{css}\n{body}");
                a.iter().zip(&b).for_each(|(a, b)| assert_eq!(a, b, "{css}\n{body}"));
            }
            last = (changes, local);
        }
        last
    })
}

#[test]
fn malowanie_bez_ukladu() {
    assert_eq!(hover("a:hover{color:red;text-decoration:none}", "<p>a <a id=x href=y>b <b>c</b></a> d"), (vec![Change::Paint], true));
    assert_eq!(hover(".r:hover b{background:red}", "<div class=r><i id=x>x</i> <b>y</b></div>"), (vec![Change::Paint], true));
    assert_eq!(hover("a:hover{color:red} a{color:red}", "<a id=x>b</a>").0, [Change::None]);
    assert_eq!(hover("a:hover::before{color:red} a::before{content:'- '}", "<div style='display:flex'><a id=x>b</a>luzem</div>").0, [Change::Paint]);
}

#[test]
fn uklad_fragmentu() {
    // Rozwijane menu: lista wyjęta z przepływu nie zmienia rozmiaru paska.
    let menu = ".m{display:flex;height:40px} li{position:relative;list-style:none} ul ul{display:none;position:absolute;top:30px;left:5px} li:hover>ul{display:block}";
    let html = "<ul class=m><li id=x>Menu<ul><li>Jeden<li>Dwa</ul><li>Obok</ul><p>dalej";
    let (changes, local) = hover(menu, html);
    assert!(matches!(changes[..], [Change::Layout(_)]) && local, "{changes:?} {local}");
    // Zmiana w pudełku o stałym rozmiarze, które leży w wierszu i ma przesunięcie.
    let boxed = ".b{display:inline-block;width:90px;height:50px;overflow:hidden;position:relative;top:7px;left:3%} .b:hover i{font-size:20px}";
    assert!(hover(boxed, "<p>tekst <span class=b id=x>a <i>b c d</i></span> dalej</p>").1);
    // Element z `position: absolute` może urosnąć, bo nikogo nie rozpycha.
    assert!(hover("#x{position:absolute;right:10px;top:5px} #x:hover{padding:9px}", "<p style='position:relative'>abc<b id=x>tekst</b>").1);
    // W elastycznym kontenerze też, gdy ma podane położenie albo nie zmienia rozmiaru.
    for (display, place, change, alone) in [
        ("flex", "left:3px;bottom:4px", "padding:9px", true),
        ("grid", "right:3px;top:0", "font-size:30px", true),
        ("flex", "width:30px;height:20px", "text-indent:4px", false),
        ("flex", "width:30px;height:20px", "", true),
        ("flex", "left:3px", "padding:9px", false),
        ("grid", "", "padding:9px", false),
    ] {
        let css = format!("p{{display:{display};position:relative;height:90px;align-items:center;justify-content:end}} #x{{position:absolute;{place}}} #x:hover{{{change}}} #x:hover i{{letter-spacing:2px}}");
        let found = hover(&css, "<p><u>abc</u><b id=x>a <i>b</i></b></p><p>c").1;
        assert!(found || !alone, "{display} {place} {change}");
    }
    // Rosnący akapit przesuwa resztę strony, więc trzeba ułożyć całość.
    assert!(!hover("p:hover{font-size:30px}", "<p id=x>a<p>b").1);
    // Numer punktu zależy od wcześniejszych, więc nie da się go policzyć z samego elementu.
    hover("li:hover{padding:3px} ol{width:200px;height:90px;overflow:hidden}", "<ol><li>a<li>b<li id=x>c</ol>");
    hover("li{overflow:hidden;height:30px} li:hover b{font-size:15px}", "<ol><li>a<li id=x><b>c</b></ol>");
    // Wspólne krawędzie tabeli: zmiana koloru i układ całej tabeli w pudełku o stałym rozmiarze.
    let table = "div{width:200px;height:100px;overflow:hidden} table{border-collapse:collapse} td{border:2px solid blue}";
    let html = "<div><table><tr><td id=x>a<td>b</table></div>";
    assert!(hover(&format!("{table} td:hover{{border-color:red}}"), html).1);
    assert!(hover(&format!("{table} td:hover{{font-size:20px}}"), html).1);
}

/// Zwykły blok, który nie zmienia rozmiaru, też układa się sam. Marginesy i elementy pływające sięgają poza niego.
#[test]
fn uklad_zwyklego_bloku() {
    let alone = |css: &str, body: &str| hover(css, body).1;
    let base = "p,h1{margin:10px 0} b{letter-spacing:0} #x:hover b{letter-spacing:1px}";
    assert!(alone(base, "<div><h1>e</h1><p id=x>a <b>bcd</b> e</p><p>f</p></div>"));
    assert!(alone(&format!("{base} section{{padding:3px 5%}}"), "<main><section><div id=x><p>a <b>bcd</b></p><p>c</p></div></section><p>f</p></main>"));
    // Margines dziecka wychodzi na zewnątrz bloku i rozpycha sąsiadów.
    assert!(!alone(&format!("{base} #x:hover p{{margin-top:40px}}"), "<p>e</p><div id=x><p>a</p></div><p>f</p>"));
    assert!(!alone(&format!("{base} #x:hover p{{margin-bottom:40px}}"), "<p>e</p><div id=x><p>a</p></div><p>f</p>"));
    // Tekst opływa obrazek spoza bloku.
    let floating = "i{float:left;width:60px;height:70px} #x{width:200px} #x:hover b{letter-spacing:1px}";
    assert!(!alone(floating, "<div><i></i><p id=x>aaa bbb <b>ccc ddd</b> eee fff ggg hhh iii jjj</p></div>"));
    assert!(alone(floating, "<div><i></i></div><div style='clear:left'><p id=x>aaa <b>ccc</b></p></div>"));
    // Element pływający, który pojawia się w środku, wystaje poza blok.
    assert!(!alone("#x:hover b{float:left;height:90px}", "<div id=x>aaa <b>ccc</b></div><p>ddd eee"));
    for (css, body) in [
        ("#x{height:50%} #x:hover b{font-size:12px}", "<div style='height:200px'><div id=x>a <b>b</b></div></div><p>c"),
        ("#x:hover b{display:none}", "<p>e</p><div id=x><b>a</b></div><p>f</p>"),
        ("#x:hover b{position:relative;top:5px}", "<div style='position:relative;left:9px'><div id=x>a <b>b</b></div></div>"),
        ("#x{margin:0 auto;width:90px} #x:hover b{letter-spacing:1px}", "<div dir=rtl><div id=x>a <b>b</b></div></div>"),
        ("#x:hover b{letter-spacing:1px}", "<center><div id=x style='width:90px'>a <b>b</b></div></center>"),
        ("#x:hover u{clear:left} u{display:block}", "<div style='float:left;width:9px;height:50px'></div><p>a</p><div id=x><u>b</u></div>"),
        ("b{overflow:hidden;display:block;height:20px;margin-top:40px} #x:hover b{margin-top:0}", "<p>a</p><div id=x><b>b</b></div><p>c"),
        ("table{border-collapse:collapse} td{border:2px solid} #x:hover b{letter-spacing:1px}", "<div><table><tr><td id=x>a <b>b</b><td>c</table></div>"),
        ("#x{position:absolute;top:5px;left:9px} #x:hover{top:auto}", "<p>a</p><div style='margin:20px'><p>c</p><b id=x>b</b></div>"),
        ("#x{position:absolute;top:5px;left:9px} #x:hover{left:auto}", "<p>a</p><div style='margin:20px'><p>c</p><b id=x>b</b></div>"),
        ("#x{position:absolute} #x:hover{padding:9px}", "<div dir=rtl style='margin:20px'><p>c</p><b id=x>b</b></div>"),
        ("li:hover b{letter-spacing:1px}", "<ol><li>a<li id=x>b <b>c</b><li>d</ol>"),
        ("main{columns:2;height:60px} #x:hover b{letter-spacing:1px}", "<main><p>a</p><div id=x>b <b>c</b></div><p>d</p><p>e</main>"),
    ] {
        hover(css, body);
    }
}

/// Element nie mieści się w starym rozmiarze, więc przeliczanie idzie wyżej, a numery pudełek dostają nowi właściciele.
#[test]
fn nieudana_proba_nie_zostawia_sladu() {
    let css = "#o{height:200px;overflow:hidden} span{display:inline-block} #x:hover{width:90px}";
    let deep = |n: usize| format!("{}<span id=x>a</span> b{}", "<span>c <i>d</i> ".repeat(n), "</span>".repeat(n));
    for n in 0..6 {
        assert!(hover(css, &format!("<p>e</p><div id=o>{}</div>", deep(n))).1, "{n}");
    }
}

#[test]
fn uklad_fragmentu_w_kolumnach() {
    let css = "main{columns:3;width:320px;height:100px;column-fill:auto} b{display:block;height:30px} s{display:block;height:80px}";
    // Zmiana koloru nie wymaga dzielenia od nowa.
    assert_eq!(hover(&format!("{css} b:hover{{color:red}}"), "<main><s></s><b id=x>a</b><p>c</main>"), (vec![Change::Paint], true));
    // Niepodzielne pudełko o stałym rozmiarze układa się samo także w dalszej kolumnie.
    assert!(hover(&format!("{css} b{{overflow:hidden}} b:hover i{{font-size:20px}}"), "<main><s></s><s></s><b id=x>a <i>b</i></b><p>c</main>").1);
    // Rosnące pudełko przesuwa resztę treści kolumn.
    hover(&format!("{css} b:hover{{height:90px}}"), "<main><s></s><b id=x>a</b><p>c</main>");
    // Cały kontener kolumn o stałym rozmiarze da się podmienić.
    hover(&format!("{css} main{{overflow:hidden}} b:hover{{height:90px}}"), "<main><s></s><b id=x>a</b><p>c</main><p>d");
}

#[test]
fn pismo_pionowe() {
    // Element pisany w poprzek otoczenia i zwykłe pudełko, w którym taki element się zmienia.
    let css = "#x{writing-mode:vertical-rl;width:90px;height:70px;overflow:hidden} #x:hover b{font-size:15px}";
    assert!(hover(css, "<p>a</p><div id=x><p>jeden <b>dwa</b></p><i>trzy</i></div><p>b").1);
    let css = "#x{width:90px;height:70px;overflow:hidden} b{display:block;writing-mode:vertical-lr;height:40px} #x:hover b{font-size:15px;color:red}";
    assert!(hover(css, "<div id=x>a<b>dwa trzy</b></div>").1);
    // Zmiana koloru nie wymaga układu także wewnątrz pisma pionowego.
    assert_eq!(hover("div{writing-mode:sideways-lr} b:hover{color:red}", "<div>a <b id=x>b</b></div>"), (vec![Change::Paint], true));
    // Wewnątrz obszaru pionowego fragment układa się razem z całą stroną.
    hover("div{writing-mode:vertical-rl} p{width:50px;height:60px;overflow:hidden} p:hover{padding:3px}", "<div>a<p id=x>b c d</p></div>");
}

/// Zwykły blok w pudełku, które przycina wiersze, i marginesy dzieci zatrzymane przez wysokość.
#[test]
fn zwykly_blok_a_przycinanie_i_marginesy() {
    for css in [
        "#o{display:-webkit-box;-webkit-box-orient:vertical;-webkit-line-clamp:2;overflow:hidden} #x:hover b{font-size:15px}",
        "#o{text-box:trim-both cap alphabetic} #x:hover b{font-size:15px}",
        "#x{height:60px} #x p{margin:20px 0} #x:hover b{font-size:15px}",
        "#x{min-height:60px} #x p{margin:20px 0} #x:hover p{height:60px;margin:0 0 20px}",
        "#x{min-height:40px} #x p{height:20px;margin:0 0 20px} #x:hover p{height:40px}",
        "#x p{margin:20px 0} #x:hover p{margin:20px 0 30px}",
    ] {
        hover(css, "<p>a</p><div id=o><div id=x><p>jeden <b>dwa</b> trzy</p></div><div>cztery<br>pięć</div></div><p>b");
    }
}

/// The replaced fragment lies at the end of the box table and the new one is smaller, so the old number no longer exists.
/// A subgrid makes layout look for the parents of all boxes in the middle of the replacement.
#[test]
fn a_shrinking_fragment_at_the_end_of_the_table() {
    let css = "main{display:grid} .s{display:grid;grid-template-columns:subgrid} #x{height:90px;width:200px;overflow:hidden} .f{display:flex} .k{display:none} #x:hover .k{display:flex}";
    let many = "<i>b</i>".repeat(9);
    assert!(hover(css, &format!("<main><p class=s>a</p></main><div id=x><div class=f><u>a</u></div><div class=k>{many}</div></div>")).1);
}

/// Boxes whose place depends on the letters, the alignment or the baseline of something else.
#[test]
fn letters_alignment_and_baselines() {
    let wide = "#x:hover{width:90px} #x{width:50px}";
    let text = "The quick brown fox jumps over the lazy dog and runs away from it.";
    for (css, body) in [
        ("p::first-letter{initial-letter:3} #x:hover{font-size:20px}", format!("<p>{text} <b id=x>{text}</b></p><p>{text}</p>")),
        ("p::first-letter{initial-letter:3 1} #x:hover{line-height:30px}", format!("<p id=x>{text}</p><p>{text}</p>")),
        ("#x:hover::first-letter{initial-letter:2}", format!("<p id=x>{text}</p><p>{text}</p>")),
        (wide, "<div style='justify-items:center'><div><div id=x>a</div></div><input style='display:block'></div>".into()),
        (wide, "<div style='width:300px'><section style='justify-self:end'><i id=x style='display:inline-block'>a</i> b</section></div>".into()),
        ("#x:hover{height:40px} #x{height:20px;overflow:hidden}", "a <div style='display:inline-block'>b<div id=x>c</div></div> d".into()),
        ("#x:hover{height:40px} #x{height:20px}", "<div style='display:inline-flex;height:30px;overflow:hidden'><div><div id=x></div>c</div></div> d".into()),
        (wide, "<div style='display:grid;align-items:last baseline;grid-template-columns:1fr 1fr'><div><div id=x>a a a a a a a</div>b</div><div>c<br>d</div></div>".into()),
        (wide, "<div style='position:relative;width:200px'><span id=x style='display:inline-block'>a</span><div style='position:absolute;display:inline'>b b b b b b b b b b b b b b b b b b b b b</div></div>".into()),
        ("#x:hover{letter-spacing:3px}", "<div lang=en style='width:80px;hyphens:auto'>extraordinary <b id=x>representation</b> of international</div>".into()),
        ("#x:hover{font-size:14px}", "<ol style='list-style-position:inside'><li>a<li id=x>b b<li>c</ol>".into()),
    ] {
        hover(css, &body);
    }
}
