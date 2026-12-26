//! Po przeliczeniu fragmentu strona musi wyglądać tak samo jak po ułożeniu jej od nowa.

use rf_css::{Cascade, Sheet, State, selector::stir::HOVER};
use rf_dom::{Document, NodeId};
use rf_layout::{Changes, Old, difference, layout};
use rf_text::Fonts;
use std::rc::Rc;

fn by_id(doc: &Document, id: &str) -> NodeId {
    doc.descendants(NodeId::ROOT).find(|&n| doc.attr(n, "id") == Some(id)).unwrap()
}

/// Moves the pointer over `#x`. Returns how many boxes got a new look when that was enough.
/// With `data-deep` everything in `#x` counts as changed.
#[track_caller]
fn hover(css: &str, body: &str) -> Option<usize> {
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
        let mut tree = layout(&doc, &mut c, &off, fonts, &natural, &|_, _, _| None, &|_| (0.0, 0.0), None).unwrap();
        let mut last = None;
        // Tam i z powrotem, bo druga zmiana trafia już na podmienione pudełka.
        for (from, to) in [(off, on), (on, off), (off, on)] {
            let touched: Vec<NodeId> = [x].into_iter().chain(doc.ancestors(x)).collect();
            let (a, b) = (c.dynamic_hits(HOVER, &doc, &touched, &from), c.dynamic_hits(HOVER, &doc, &touched, &to));
            let nodes: Vec<NodeId> = a.iter().filter(|h| !b.contains(h)).chain(b.iter().filter(|h| !a.contains(h))).map(|h| h.2).collect();
            let mut look = |c: &mut Cascade, old| layout(&doc, c, &to, fonts, &natural, &|_, _, _| None, &|_| (0.0, 0.0), old).unwrap();
            let changes = Changes { nodes: nodes.into_iter().collect(), deep: doc.attr(x, "data-deep").map(|_| x).into_iter().collect(), looks: true, ..Changes::default() };
            tree = look(&mut c, Some(Old { tree, changes: Some(&changes), void: false, rest: None }));
            if let Some(d) = difference(&tree, &look(&mut cascade(), None)) {
                panic!("{:?}\n{css}\n{body}\n{d}", changes.nodes);
            }
            if tree.painted.is_some() {
                // Boxes without joining have the same numbers in both trees.
                let whole = look(&mut cascade(), None);
                assert!(tree.leads.is_empty() || tree.leads == whole.leads, "first line, {css}\n{body}");
            }
            last = tree.painted.as_ref().map(Vec::len);
        }
        last
    })
}

#[test]
fn malowanie_bez_ukladu() {
    assert_eq!(hover("a:hover{color:red;text-decoration:none}", "<p>a <a id=x href=y>b <b>c</b></a> d"), Some(4));
    assert_eq!(hover(".r:hover b{background:red}", "<div class=r><i id=x>x</i> <b>y</b></div>"), Some(2));
    assert_eq!(hover("a:hover{color:red} a{color:red}", "<a id=x>b</a>"), Some(0));
    assert_eq!(hover("a:hover::before{color:red} a::before{content:'- '}", "<div style='display:flex'><a id=x>b</a>luzem</div>"), Some(2));
}

/// Trees with vertical text or a first line are never joined with new ones, and still get new colours without a layout.
#[test]
fn colours_where_trees_are_not_joined() {
    let link = "a:hover{color:red;text-decoration:none}";
    let text = "<p>a <a id=x href=y>b <b>c</b></a> d<p>e";
    for more in ["p{writing-mode:vertical-rl}", "body{writing-mode:vertical-lr}", "p+p::first-line{color:green}", "p::first-line{background:lime}"] {
        assert_eq!(hover(&format!("{link} {more}"), text), Some(4), "{more}");
    }
    // The layout gives lines between columns their colour.
    assert_eq!(hover("div{columns:2;column-rule:2px solid;height:20px} div:hover{color:red} b{writing-mode:vertical-rl;display:block}", "<div id=x>a<br>b<br>c</div><b>c</b>"), None);
    // Something that goes away, or comes back as another kind of box, isn't a new colour.
    for display in ["none", "inline", "flex"] {
        assert_eq!(hover(&format!("div:hover p{{display:{display}}} b{{writing-mode:vertical-rl;display:block}}"), "<div id=x>a<p>b</p></div><b>c</b>"), None, "{display}");
    }
    assert_eq!(hover(".r:hover b{background:red} p{writing-mode:vertical-rl}", "<div class=r><i id=x>x</i> <b>y</b></div><p>z"), Some(2));
    // Generated content takes part, when it is clear which style is whose.
    let vertical = "p+p{writing-mode:vertical-rl}";
    assert_eq!(hover(&format!("a:hover{{color:red}} b{{color:blue}} a::after{{content:'!'}} {vertical}"), text), Some(4));
    assert_eq!(hover(&format!("b:hover,a:hover b{{color:red}} a::after{{content:'!'}} a::before{{content:'?'}} {vertical}"), text), Some(2));
    assert_eq!(hover(&format!("a:hover{{color:red}} a::after{{content:'!'}} a::before{{content:'?'}} {vertical}"), text), None);
    assert_eq!(hover(&format!("a:hover::after{{font-size:30px}} a::after{{content:'!'}} {vertical}"), text), None);
    // What isn't a colour, or comes from the first line itself, takes a layout.
    for css in ["a:hover{font-size:20px} p+p{writing-mode:vertical-rl}", "a{color:inherit} a:hover{color:red} p::first-line{color:green}", "p:hover{color:red} p::first-line{background:lime}", "a:hover::before{content:'- '} p+p{writing-mode:vertical-rl}", "a:hover{display:none} p+p{writing-mode:vertical-rl}"] {
        assert_eq!(hover(css, text), None, "{css}");
    }
}

#[test]
fn uklad_fragmentu() {
    // Rozwijane menu: lista wyjęta z przepływu nie zmienia rozmiaru paska.
    let menu = ".m{display:flex;height:40px} li{position:relative;list-style:none} ul ul{display:none;position:absolute;top:30px;left:5px} li:hover>ul{display:block}";
    let html = "<ul class=m><li id=x>Menu<ul><li>Jeden<li>Dwa</ul><li>Obok</ul><p>dalej";
    let changes = hover(menu, html);
    assert_eq!(changes, None);
    // Zmiana w pudełku o stałym rozmiarze, które leży w wierszu i ma przesunięcie.
    let boxed = ".b{display:inline-block;width:90px;height:50px;overflow:hidden;position:relative;top:7px;left:3%} .b:hover i{font-size:20px}";
    hover(boxed, "<p>tekst <span class=b id=x>a <i>b c d</i></span> dalej</p>");
    // Element z `position: absolute` może urosnąć, bo nikogo nie rozpycha.
    hover("#x{position:absolute;right:10px;top:5px} #x:hover{padding:9px}", "<p style='position:relative'>abc<b id=x>tekst</b>");
    // W elastycznym kontenerze też, gdy ma podane położenie albo nie zmienia rozmiaru.
    for (display, place, change) in [
        ("flex", "left:3px;bottom:4px", "padding:9px"),
        ("grid", "right:3px;top:0", "font-size:30px"),
        ("flex", "width:30px;height:20px", "text-indent:4px"),
        ("flex", "width:30px;height:20px", ""),
        ("flex", "left:3px", "padding:9px"),
        ("grid", "", "padding:9px"),
    ] {
        let css = format!("p{{display:{display};position:relative;height:90px;align-items:center;justify-content:end}} #x{{position:absolute;{place}}} #x:hover{{{change}}} #x:hover i{{letter-spacing:2px}}");
        hover(&css, "<p><u>abc</u><b id=x>a <i>b</i></b></p><p>c");
    }
    // Rosnący akapit przesuwa resztę strony, więc trzeba ułożyć całość.
    hover("p:hover{font-size:30px}", "<p id=x>a<p>b");
    // Numer punktu zależy od wcześniejszych, więc nie da się go policzyć z samego elementu.
    hover("li:hover{padding:3px} ol{width:200px;height:90px;overflow:hidden}", "<ol><li>a<li>b<li id=x>c</ol>");
    hover("li{overflow:hidden;height:30px} li:hover b{font-size:15px}", "<ol><li>a<li id=x><b>c</b></ol>");
    // Wspólne krawędzie tabeli: zmiana koloru i układ całej tabeli w pudełku o stałym rozmiarze.
    let table = "div{width:200px;height:100px;overflow:hidden} table{border-collapse:collapse} td{border:2px solid blue}";
    let html = "<div><table><tr><td id=x>a<td>b</table></div>";
    hover(&format!("{table} td:hover{{border-color:red}}"), html);
    hover(&format!("{table} td:hover{{font-size:20px}}"), html);
}

/// The width of a box across all columns goes to their container past the boxes between them, also when those keep their size.
#[test]
fn boxes_across_columns_keep_their_width() {
    let css = "b{columns:2;position:absolute;top:anchor(bottom)} q{display:block;width:70px;column-span:all} #x:hover{color:red}";
    hover(css, "<div><b><span><q></q></span></b></div><p id=x>a");
    hover(css, "<div><b><span><q></q></span><i id=x>a</i></b></div>");
    // The columns can come after the width was first asked for.
    hover("div{float:left} b{display:block} #x:hover{columns:2} q{display:block;width:70px;column-span:all}", "<div>a<b id=x><span><q></q></span></b></div>");
}

/// A new `::after` isn't there yet just because a child without a box has the same one.
#[test]
fn generated_content_of_a_child_without_a_box() {
    let css = "s{display:contents} s::after{content:'!'}";
    assert_eq!(hover(&format!("{css} #x:hover::after{{content:'!'}}"), "<div id=x>a<s>b</s></div>"), None);
    assert_eq!(hover(&format!("{css} #x:hover{{color:red}}"), "<div><p id=x>a</p><s>b</s></div>"), Some(2));
}

/// One change stays in its element and another turns out to need the whole page, where it makes no difference.
/// The whole page is then equal to the tree at hand, but not to what was painted.
#[test]
fn half_done_changes_are_not_only_colours() {
    let css = ".t{text-box:trim-both cap alphabetic} b{position:absolute;top:50px;left:0} section{width:80px;height:60px;overflow:hidden} .r:hover section{color:black}";
    let html = "<div class=r><i id=x>x</i> <b>one <u>u</u></b><div class=t><section>two</section></div></div>";
    assert_eq!(hover(css, html), Some(0));
    for one in ["u{letter-spacing:9px}", "i{color:red}", "b{color:red}"] {
        assert_eq!(hover(&format!("{css} .r:hover {one}"), html), None, "{one}");
    }
}

/// Zwykły blok, który nie zmienia rozmiaru, też układa się sam. Marginesy i elementy pływające sięgają poza niego.
#[test]
fn uklad_zwyklego_bloku() {
    let alone = |css: &str, body: &str| drop(hover(css, body));
    let base = "p,h1{margin:10px 0} b{letter-spacing:0} #x:hover b{letter-spacing:1px}";
    alone(base, "<div><h1>e</h1><p id=x>a <b>bcd</b> e</p><p>f</p></div>");
    alone(&format!("{base} section{{padding:3px 5%}}"), "<main><section><div id=x><p>a <b>bcd</b></p><p>c</p></div></section><p>f</p></main>");
    // Margines dziecka wychodzi na zewnątrz bloku i rozpycha sąsiadów.
    alone(&format!("{base} #x:hover p{{margin-top:40px}}"), "<p>e</p><div id=x><p>a</p></div><p>f</p>");
    alone(&format!("{base} #x:hover p{{margin-bottom:40px}}"), "<p>e</p><div id=x><p>a</p></div><p>f</p>");
    // Tekst opływa obrazek spoza bloku.
    let floating = "i{float:left;width:60px;height:70px} #x{width:200px} #x:hover b{letter-spacing:1px}";
    alone(floating, "<div><i></i><p id=x>aaa bbb <b>ccc ddd</b> eee fff ggg hhh iii jjj</p></div>");
    alone(floating, "<div><i></i></div><div style='clear:left'><p id=x>aaa <b>ccc</b></p></div>");
    // Element pływający, który pojawia się w środku, wystaje poza blok.
    alone("#x:hover b{float:left;height:90px}", "<div id=x>aaa <b>ccc</b></div><p>ddd eee");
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
        hover(css, &format!("<p>e</p><div id=o>{}</div>", deep(n)));
    }
}

#[test]
fn uklad_fragmentu_w_kolumnach() {
    let css = "main{columns:3;width:320px;height:100px;column-fill:auto} b{display:block;height:30px} s{display:block;height:80px}";
    // Zmiana koloru nie wymaga dzielenia od nowa.
    assert_eq!(hover(&format!("{css} b:hover{{color:red}}"), "<main><s></s><b id=x>a</b><p>c</main>"), Some(2));
    // Niepodzielne pudełko o stałym rozmiarze układa się samo także w dalszej kolumnie.
    hover(&format!("{css} b{{overflow:hidden}} b:hover i{{font-size:20px}}"), "<main><s></s><s></s><b id=x>a <i>b</i></b><p>c</main>");
    // Rosnące pudełko przesuwa resztę treści kolumn.
    hover(&format!("{css} b:hover{{height:90px}}"), "<main><s></s><b id=x>a</b><p>c</main>");
    // Cały kontener kolumn o stałym rozmiarze da się podmienić.
    hover(&format!("{css} main{{overflow:hidden}} b:hover{{height:90px}}"), "<main><s></s><b id=x>a</b><p>c</main><p>d");
}

#[test]
fn pismo_pionowe() {
    // Element pisany w poprzek otoczenia i zwykłe pudełko, w którym taki element się zmienia.
    let css = "#x{writing-mode:vertical-rl;width:90px;height:70px;overflow:hidden} #x:hover b{font-size:15px}";
    hover(css, "<p>a</p><div id=x><p>jeden <b>dwa</b></p><i>trzy</i></div><p>b");
    let css = "#x{width:90px;height:70px;overflow:hidden} b{display:block;writing-mode:vertical-lr;height:40px} #x:hover b{font-size:15px;color:red}";
    hover(css, "<div id=x>a<b>dwa trzy</b></div>");
    hover("div{writing-mode:sideways-lr} b:hover{color:red}", "<div>a <b id=x>b</b></div>");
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
    hover(css, &format!("<main><p class=s>a</p></main><div id=x><div class=f><u>a</u></div><div class=k>{many}</div></div>"));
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

/// A part of a table or a line that is an item of a grid is a block, however its style puts it.
#[test]
fn items_are_blocks_whatever_they_were() {
    for part in ["table-cell", "table-row", "table-row-group", "table-column", "table-caption", "inline", "inline-block"] {
        for inside in ["", "text", "<p>a</p>", "a<p>b</p>", "<s></s>a"] {
            hover(&format!("div{{display:grid}} #x{{display:{part}}} #x:hover{{display:block}} s{{display:table-cell}}"), &format!("<div><b id=x>{inside}</b></div>"));
        }
    }
}

/// A marker in a box hidden by `line-clamp` stays hidden when the box is laid out after that. A box moved by a percentage
/// of a height that only the layout knows gives the same last baseline later.
#[test]
fn hidden_markers_and_percent_shifts() {
    let clamp = "body{display:-webkit-box;-webkit-box-orient:vertical;-webkit-line-clamp:2} div{will-change:transform} p{margin:0;position:absolute;display:list-item;list-style:inside disc} s{display:block} #x{display:none} #x:hover{display:block}";
    hover(clamp, "<s>a</s><s id=x>b</s><div><p>c</p></div>");
    let shift = "body{line-height:15px} #x{display:flex;align-items:last baseline;position:absolute;top:anchor(bottom)} ul{margin:10px 0} h1{margin:10px 0;font:inherit;position:relative;top:10%;display:grid}";
    hover(shift, "<div id=x data-deep><b></b><ul><h1>a</h1></ul></div>");
}

/// The numbers of a list and closed quotations depend on nothing outside, so a change next to them leaves the boxes around alone.
#[test]
fn numbers_of_a_list_stay_when_something_else_changes() {
    let list = "<section><div><ol><li>a<li>b<li>c</ol></div></section>";
    let made = |css: &str, more: &str| {
        let doc = rf_html::parse(&format!("<!doctype html><body><p id=x>one</p>{more}"));
        let fonts = Fonts::system();
        let mut c = Cascade::new(vec![Rc::new(Sheet::parse(css.to_owned()))], (800.0, 600.0), doc.quirks);
        let off = State::default();
        let mut look = |state: &State, old| layout(&doc, &mut c, state, &fonts, &|_, _| None, &|_, _, _| None, &|_| (0.0, 0.0), old).unwrap();
        let tree = look(&off, None);
        let before = tree.boxes.len();
        let x = by_id(&doc, "x");
        let changes = Changes { nodes: [x].into_iter().collect(), ..Changes::default() };
        look(&State { hover: Some(x), ..off }, Some(Old { tree, changes: Some(&changes), void: false, rest: None })).boxes.len() - before
    };
    let css = "p:hover{padding:9px} li{counter-increment:list-item n} ol{counter-reset:n} ";
    assert_eq!(made(css, list), made(css, ""));
    assert_eq!(made(&format!("{css} li::before{{content:counter(n)}}"), list), made(css, ""));
    let quote = "<section><div><p>a <q>b <q>c</q></q></p></div></section>";
    assert_eq!(made(css, quote), made(css, ""));
    // Something in the list is numbered through the whole page. As long as the number stays, so does everything.
    let through = "<body><style></style><section><ol><li>a<li>b <i>c</i><li>d</ol></section>";
    let all = "body{counter-reset:all} i::before{counter-increment:all;content:counter(all)}";
    assert_eq!(made(&format!("{css} {all}"), through), made(&format!("{css} {all}"), "<style></style>"));
    assert_eq!(made(&format!("{css} {all} b::before{{content:open-quote}}"), &format!("<b></b>{quote}")), made(&format!("{css} {all} b::before{{content:open-quote}}"), "<b></b>"));
    for css in ["#x:hover::before{content:open-quote}", "#x:hover{quotes:'<' '>'}", "p::before{content:open-quote} #x:hover::after{content:close-quote}"] {
        hover(css, &format!("<p id=x>one <q>two</q></p>{quote}<div><q>three</q></div>"));
    }
    for css in ["#x:hover{counter-increment:all}", "#x:hover{counter-set:all 2}", "div:hover{contain:style}", "div:hover{counter-reset:all}"] {
        hover(&format!("{all} {css}"), "<div><p id=x>one<i></i></p><ol><li>a<li>b <i>c</i><li>d</ol></div><p><i>e</i></p>");
    }
    // `counters()` shows the ones from outside, too.
    assert!(made(&format!("{css} li::before{{content:counters(n,'.')}}"), list) > made(css, ""));
    // Changes that do reach the numbers.
    for css in ["#x:hover{counter-increment:n 3}", "#x:hover{counter-reset:list-item 5}", "body:hover{counter-reset:n 5}"] {
        for more in ["", "ol{counter-reset:none}", "ol{display:contents}", "section{contain:style}"] {
            let numbers = "li::before{content:counter(n) counters(n,'.')} li{counter-increment:n}";
            hover(&format!("{css} {numbers} {more}"), &format!("<p id=x>one</p>{list}<ol><li>d<ul style='list-style:decimal'><li>e</ul></ol>"));
        }
    }
}

/// Which of its places an element takes is the same after its container has moved, though the coordinates are rounded another way.
/// Here it sticks out by a round number that used to be the limit, or has as much room above its anchor as below.
#[test]
fn a_moved_element_chooses_the_same_place() {
    let sticks = "div{height:100px} s{padding-top:30.35px} b{height:69.7px;position-try-fallbacks:--less} @position-try --less{height:20px}";
    let level = "div{height:100.2px} s{padding-top:40.1px} i{display:block;height:20px;anchor-name:--a} b{position-anchor:--a;position-area:top;height:9px;position-try-fallbacks:--under;position-try-order:most-height} @position-try --under{position-area:bottom}";
    for css in [sticks, level] {
        for i in 0..60 {
            let css = format!("div{{position:relative}} s,u{{display:block}} u{{padding-top:7.7px}} b{{position:absolute;width:9px}} {css} #x{{height:{}px}} #x:hover{{height:{}px}}", i as f32 * 3.1 + 0.15, i as f32 * 7.37);
            hover(&css, "<p id=x></p><u><u><div><s><i></i><b></b></s></div></u></u>");
        }
    }
}

/// A `<select>` is no container of columns, also when it stands in one and something else on the page changes.
#[test]
fn a_select_has_no_columns() {
    for select in ["<select class=c style='height:80px'><option>a a a a</select>", "<select class=c size=3><option>a<option>b<option>c</select>", "<select class=c style='writing-mode:vertical-rl;height:80px'><option>a a a a</select>"] {
        for around in ["", "display:grid"] {
            hover(".c{columns:3} .c::before{content:'a';display:block} #x:hover{height:40px}", &format!("<div style='{around}'><div class=c>{select}</div><p id=x>b</p></div>"));
        }
        let place = |css: &str| {
            let doc = rf_html::parse(&format!("<!doctype html><body>{select}"));
            let mut c = Cascade::new(vec![Rc::new(Sheet::parse(css.to_owned()))], (800.0, 600.0), doc.quirks);
            let tree = layout(&doc, &mut c, &State::default(), &Fonts::system(), &|_, _| None, &|_, _, _| None, &|_| (0.0, 0.0), None).unwrap();
            tree.boxes.iter().filter(|b| b.node.is_some()).map(|b| (b.x, b.y, b.w, b.h)).collect::<Vec<_>>()
        };
        assert_eq!(place(".c{columns:3}"), place(""), "{select}");
    }
}
