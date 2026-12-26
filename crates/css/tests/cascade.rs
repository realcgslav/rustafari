use rf_css::{
    Cascade, Color, FontUnits, Len, Paint, Pseudo, Sheet, State, Style,
    cascade::StateHit,
    counter::Numbering,
    selector::stir,
    sheet::{media, supports},
    style::{Align, BgSize, BorderStyle, Composite, Display, Fill, GridLine, Image, LineHeight, Part, RefBox, Repeat, Size, Track},
};
use rf_dom::{Document, NodeId};
use std::{cell::RefCell, rc::Rc};

/// Styl elementu o identyfikatorze `t`.
fn style_in(html: &str, css: &[&str]) -> (Rc<Style>, Cascade, Document, NodeId) {
    let doc = rf_html::parse(&format!("<!doctype html>{html}"));
    let sheets = css.iter().map(|c| Rc::new(Sheet::parse(c.to_string()))).collect();
    let mut c = Cascade::new(sheets, (1000.0, 800.0), doc.quirks);
    let t = doc.descendants(NodeId::ROOT).find(|&n| doc.attr(n, "id") == Some("t")).unwrap();
    let mut chain: Vec<NodeId> = std::iter::successors(Some(t), |&n| doc.parent(n)).filter(|&n| n != NodeId::ROOT).collect();
    chain.reverse();
    let mut style: Option<Rc<Style>> = None;
    for n in chain {
        style = Some(c.style(&doc, n, style.as_ref(), &State::default()));
    }
    (style.unwrap(), c, doc, t)
}

fn style(html: &str, css: &str) -> Rc<Style> {
    style_in(html, &[css]).0
}

fn px(s: &Size) -> f32 {
    if let Size::Len(l) = s { l.resolve(100.0) } else { panic!("{s:?}") }
}

const RED: Color = Color::rgb(255, 0, 0);
const LIME: Color = Color::rgb(0, 255, 0);

/// Każda reguła ustawia `lime`, jeśli selektor ma trafić, a `red`, jeśli nie ma.
#[test]
fn selektory() {
    let html = r#"<div class="a b" lang="en-US"><p>x</p><p id=t class="c d" data-x="Foo bar" title><b></b></p><span></span></div>"#;
    let hit = [
        "p", "*", "#t", ".c", ".c.d", "div p", "div > p", "p + p", "p ~ p", ".a > .c", "p:nth-child(2)", "p:nth-child(even)", "p:nth-child(-n+2)",
        "p:nth-last-child(2)", "p:last-of-type", "p:not(.x)", ":is(.x, .c)", ":where(p)", "[data-x]", "[data-x='foo BAR' i]", "[data-x~=bar]",
        "[data-x^=Foo]", "[data-x$=bar]", "[data-x*='o b']", "p:has(b)", "p:has(> b)", "p:has(+ span)", "div:not(p) > p", "body .b #t", "p:not(:first-child, .x)",
        "[title]", "P.c", ".\\63", "html:root p", "p/**/.c", ":is(:unknown, p)", "div:lang(en) p",
        "div:has(> p > b) .c", "div:has(p + p b) .c", "div:has(> p + p) .c", "p:has(~ span)",
    ];
    let miss = [
        "p:first-child", "span", "div + p", "p > p", ".c .d", "p:nth-child(odd)", "[data-x=foo]", "p:empty", "p:not(.c)", "p:has(i)", "p:hover", "p::before",
        ":is()", "p:only-child", "p, :unknown", "p >", "a:visited", "b #t", "p:has(~ p)",
        "div:has(> b) .c", ".c:has(p b)", ".c:has(+ span b)", "div:has(> span b) .c",
    ];
    for s in hit {
        assert_eq!(style(html, &format!("{s} {{ color: lime }}")).color, LIME, "powinien trafić: {s}");
    }
    for s in miss {
        assert_eq!(style(html, &format!("{s} {{ color: red }}")).color, Color::BLACK, "nie powinien trafić: {s}");
    }
}

#[test]
fn kolejnosc_kaskady() {
    let h = "<p id=t class=c style='color: lime'>";
    let plain = "<p id=t class=c>";
    for (html, css) in [
        (plain, "#t{color:lime} .c{color:red} p{color:red}"),
        (plain, "p{color:red} p{color:lime}"),
        (h, "#t{color:red}"),
        ("<p id=t class=c style='color:red'>", ".c{color:lime!important}"),
        (plain, "p{color:lime ! important} #t{color:red}"),
        // Poza warstwą wygrywa ze wszystkimi warstwami, a przy `!important` odwrotnie.
        (plain, "@layer a{#t{color:red}} p{color:lime}"),
        (plain, "@layer a,b; @layer b{p{color:lime}} @layer a{#t{color:red}}"),
        (plain, "@layer a{p{color:lime!important}} #t{color:red!important}"),
        (plain, "@layer a{p{color:lime} @layer b{#t{color:red}}}"),
        // Niepoprawna deklaracja nie nadpisuje poprawnej.
        (plain, "p{color:lime;color:nonsense;color:rgb(1,2}"),
        (plain, "p{color:lime;;}; p{color:red}"),
        (plain, "@media (min-width:900px){p{color:lime}} @media (max-width:900px){p{color:red}}"),
        (plain, "@supports (display:grid) and (not (foo:bar)){p{color:lime}} @supports (foo:bar){p{color:red}}"),
        // Zagnieżdżanie.
        (plain, "body{.c{color:lime}} .c{&.x{color:red}}"),
        (plain, ".c{color:red; &#t{color:lime} }"),
        (plain, ".c{@media (width >= 500px){color:lime}}"),
        (plain, ":where(#t){color:red} p{color:lime}"),
        (plain, "@unknown foo{p{color:red}} @charset 'x'; p{color:lime}"),
        (plain, "<!-- p{color:lime} -->"),
        (plain, "p{color:lime"),
    ] {
        assert_eq!(style(html, css).color, LIME, "{html} {css}");
    }
}

#[test]
fn cofanie_do_stylu_przegladarki() {
    assert_eq!(style("<p id=t>", "p{display:inline} #t{display:revert;margin:revert}").display, Display::Block);
    let s = style("<b id=t>", "body{font-size:10px} b{font-weight:100;font-size:2em;color:red} #t{font-weight:revert;color:revert}");
    assert_eq!((s.font_weight, s.font_size, s.color), (700, 20.0, Color::BLACK));
    assert_eq!(style("<p id=t>", "#t{display:unset}").display, Display::Inline);
}

#[test]
fn zmienne() {
    let h = "<div class=o><p id=t>";
    for css in [
        "div{--c:lime} p{color:var(--c)}",
        "p{color:var(--x, lime)}",
        "p{color:var(--x, var(--y, lime))}",
        "div{--a:0;--b:255} p{color:rgb(var(--a),var(--b),var(--a))}",
        "div{--a:var(--b);--b:lime} p{color:var(--a)}",
        "div{--c:red} p{--c:lime;color:var(--c)}",
        // Błędna zmienna zeruje wartość do odziedziczonej.
        "div{color:lime} p{color:red;color:var(--brak)}",
        "div{color:lime;--a:var(--b);--b:var(--a)} p{color:var(--a)}",
    ] {
        assert_eq!(style(h, css).color, LIME, "{css}");
    }
    assert_eq!(px(&style(h, "p{--s:4px;margin:calc(var(--s)*2) var(--s)}").margin_top), 8.0);
}

/// The `/` between the rows and the columns of a grid isn't the one in `calc()`, nor in the comment put after a variable.
#[test]
fn rows_and_columns_of_a_grid() {
    let grid = |css: &str| {
        let s = style("<p id=t>", &format!("p{{--h:4px;{css}}}"));
        ["grid-template-rows", "grid-template-columns", "grid-template-areas"].map(|p| s.css(p).unwrap()).join(" | ")
    };
    let want = grid("grid-template-rows:12px 4px;grid-template-columns:1fr 20px;grid-template-areas:'a b' 'c c'");
    assert_eq!(want, "12px 4px | 1fr 20px | \"a b\" \"c c\"");
    for css in ["grid-template:'a b' 12px 'c c' var(--h) / 1fr 20px", "grid:'a b' 12px 'c c' var(--no, 4px)/1fr calc(40px / 2)"] {
        assert_eq!(grid(css), want, "{css}");
    }
    assert_eq!(grid("grid-template:var(--h) / calc(40px / 2) 1fr"), "4px | 20px 1fr | none");
    assert_eq!(grid("grid:auto-flow var(--h) / 1fr"), "none | 1fr | none");
    assert_eq!(grid("grid-template:1px / 2px / 3px"), "none | none | none");
}

/// Zmienne leżą w warstwach, a co kilka poziomów zestaw powstaje od nowa.
#[test]
fn zmienne_w_glebokim_drzewie() {
    let depth = 40;
    let html = format!("{}<p id=t>", (0..depth).map(|i| format!("<div class=d{i}>")).collect::<String>());
    let rules: String = (0..depth).map(|i| format!(".d{i}{{--v{i}:{i}px;--last:{i}px}}")).collect();
    let css = format!(":root{{--a:7px;--b:9px}}.d3{{--b:initial}}{rules}");
    for (value, expected) in [("var(--a)", 7.0), ("var(--b,1px)", 1.0), ("var(--v0)", 0.0), ("var(--v17)", 17.0), ("var(--last)", 39.0)] {
        assert_eq!(px(&style(&html, &format!("{css}p{{margin-top:{value}}}")).margin_top), expected, "{value}");
    }
    // Ta sama wartość co u rodzica nie tworzy nowego zestawu.
    let (style, mut c, doc, t) = style_in("<div><p id=t>", &["*{--a:1px;--b:var(--a)}"]);
    let parent = c.style(&doc, doc.parent(t).unwrap(), None, &State::default());
    assert_eq!(*style.vars, *parent.vars);
    assert!(Rc::ptr_eq(&c.style(&doc, t, Some(&parent), &State::default()).vars, &parent.vars));
}

/// Elements with the same declarations of variables share one set, unless a value depends on the element.
#[test]
fn elements_share_their_variables() {
    let css = "body{--k:5px} *{--a:1px;--b:calc(var(--a) + var(--k))} .own{--a:2px} p{width:var(--b)} [data-w]{--k:attr(data-w type(<length>), 3px)}";
    let html = "<p class=x>1</p><p id=t class=y>2</p><p class=own>3</p><p style='--a:7px'>4</p><p data-w=8px>5</p><p data-w=9px>6</p>";
    let (_, mut c, doc, t) = style_in(html, &[css]);
    let parent = c.style(&doc, doc.parent(t).unwrap(), None, &State::default());
    let all: Vec<_> = doc.children(doc.parent(t).unwrap()).filter(|&n| doc.is_html(n, "p")).map(|n| c.style(&doc, n, Some(&parent), &State::default())).collect();
    assert!(Rc::ptr_eq(&all[0].vars, &all[1].vars));
    let value = |i: usize, name: &str| all[i].vars.get(name).unwrap().replace("/**/", "");
    assert_eq!([value(1, "--a"), value(2, "--a"), value(3, "--a")], ["1px", "2px", "7px"]);
    assert_eq!([value(0, "--k"), value(4, "--k"), value(5, "--k")], ["5px", "8px", "9px"]);
    assert_eq!(value(5, "--b"), "calc(1px + 9px)");
}

#[test]
fn jednostki_i_dziedziczenie() {
    let s = style("<div><p id=t>", "html{font-size:10px} div{font-size:2em;line-height:1.5em} p{font-size:50%;width:2em;height:3rem;margin:1em 10%}");
    assert_eq!((s.font_size, px(&s.width), px(&s.height)), (10.0, 20.0, 30.0));
    assert_eq!((px(&s.margin_top), px(&s.margin_left)), (10.0, 10.0));
    assert_eq!(s.line_height_px(0.0), 30.0);
    // Pismo o stałej szerokości: 13 px domyślnie, ale podany rozmiar zostaje.
    assert_eq!(style("<code id=t>", "").font_size, 13.0);
    assert_eq!(style("<code id=t>", "code{font-size:16px}").font_size, 16.0);
    assert_eq!(style("<code id=t>", "code{font-family:X,monospace}").font_size, 16.0);
    let s = style("<div><p id=t>", "div{border:1px solid red;color:red} p{border:inherit;all:unset}");
    assert_eq!((s.border_top_width, s.color, s.display), (0.0, RED, Display::Inline));
}

#[test]
fn siatka() {
    let s = style("<p id=t>", "p{grid:subgrid [a b] [] repeat(auto-fill,[c]) / auto-flow dense 10px;grid-row:x 2/span y;display:inline grid-lanes}");
    assert!(s.grid_rows.subgrid && s.grid_rows.parts.len() == 3 && s.grid_flow == (true, true) && s.grid_auto_columns.is_some());
    assert_eq!((&s.grid_row_start, &s.grid_row_end), (&GridLine::Named("x".into(), Some(2)), &GridLine::Span(1, Some("y".into()))));
    assert_eq!(s.display, Display::InlineGridLanes);
    // Nierówne wiersze i obszary, które nie są prostokątami, unieważniają deklarację.
    for bad in ["'a b' 'a'", "'a b' 'b a'", "'a b a'", "''"] {
        assert!(style("<p id=t>", &format!("p{{grid-template-areas:{bad}}}")).grid_areas.is_none(), "{bad}");
    }
    let s = style("<p id=t>", "p{grid-lanes:row fill-reverse 'a ..b' 10px 1fr}");
    assert_eq!((s.grid_rows.parts.len(), s.grid_areas.as_ref().unwrap().len(), s.grid_lanes.fill_reverse), (2, 3, true));
}

#[test]
fn skroty() {
    let s = style("<p id=t>", "p{margin:1px 2px 3px;border:2px solid red;border-left:0;padding-inline:5px 6px;inset-block-start:7px}");
    assert_eq!([&s.margin_top, &s.margin_right, &s.margin_bottom, &s.margin_left].map(px), [1.0, 2.0, 3.0, 2.0]);
    assert_eq!((s.border_top_width, s.border_left_width, s.border_top_color), (2.0, 0.0, Paint::Color(RED)));
    assert_eq!((s.padding_left.resolve(0.0), s.padding_right.resolve(0.0), px(&s.top)), (5.0, 6.0, 7.0));

    let s = style("<p id=t>", "p{flex:1;font:italic bold 20px/2 'A B',Foo Bar,serif;background:url(a.png) no-repeat center/cover,red}");
    assert_eq!((s.flex_grow, s.flex_shrink, px(&s.flex_basis)), (1.0, 1.0, 0.0));
    assert_eq!((s.italic, s.font_weight, s.font_size, s.line_height_px(0.0)), (true, 700, 20.0, 40.0));
    assert_eq!(s.font_family.as_deref().unwrap().iter().map(|f| &**f).collect::<Vec<_>>(), ["A B", "Foo Bar", "serif"]);
    assert_eq!(s.bg_color, Paint::Color(RED));
    assert_eq!(s.rare.bg_image.as_deref().unwrap()[0], Image::Url("a.png".into()));

    let s = style("<p id=t>", "p{grid-template-columns:[a] 1fr repeat(2,minmax(10px,2fr)) [b];grid-area:2/span 3;place-items:center end}");
    let parts = &s.grid_columns.parts;
    assert_eq!(parts.iter().filter(|p| matches!(p, Part::Track(_))).count(), 3);
    assert_eq!(parts[..2], [Part::Names(vec!["a".into()]), Part::Track(Track::Fr(1.0))]);
    assert_eq!((&s.grid_row_start, &s.grid_column_start, &s.grid_row_end), (&GridLine::Line(2), &GridLine::Span(3, None), &GridLine::Auto));
    assert_eq!((s.align_items, s.justify_items), (Align::Center, Align::End));

    let s = style("<p id=t>", "p{background:linear-gradient(to right,red 10%,rgb(0 0 0/.5) 50% 60%)} p{outline:thin dotted}");
    let Image::Gradient(g) = &s.rare.bg_image.as_deref().unwrap()[0] else { panic!() };
    assert_eq!((g.stops.len(), s.outline_width, s.outline_style), (3, 1.0, BorderStyle::Dotted));
}

#[test]
fn atrybuty_wygladu() {
    let s = style("<table bgcolor=ff0000 width=50% cellpadding=3 border=1><tr><td id=t align=center width=20>", "");
    assert_eq!((px(&s.width), s.padding_left.resolve(0.0), s.border_top_width), (20.0, 3.0, 1.0));
    // Atrybut przegrywa z dowolną regułą autora.
    assert_eq!(style("<table><tr><td id=t bgcolor=red>", "*{background:lime}").bg_color, Paint::Color(LIME));
    let frame = |a: &str| style(&format!("<iframe id=t {a}></iframe>"), "").border_top_width;
    assert_eq!(["", "frameborder=1", "frameborder=0", "FrameBorder=no", "border=0"].map(frame), [2.0, 2.0, 0.0, 0.0, 2.0]);
    let body = |a: &str| { let s = style(&format!("<body id=t {a}>"), ""); (px(&s.margin_left), px(&s.margin_right), px(&s.margin_top), px(&s.margin_bottom)) };
    assert_eq!(body("leftmargin=0 topmargin=0"), (0.0, 0.0, 0.0, 0.0));
    assert_eq!(body("leftmargin=5 marginwidth=7 marginheight=x"), (7.0, 7.0, 8.0, 8.0));
    // Wartość atrybutu nie może przemycić własnych deklaracji.
    assert_eq!(style("<font id=t color='red;display:none'>", "").display, Display::Inline);
}

#[test]
fn pseudoelementy_i_wspoldzielenie() {
    let (own, mut c, doc, t) = style_in("<ul><li>a<li>b<li id=t>c", &["li::before{content:'x' attr(id);color:lime}"]);
    let before = c.pseudo(&doc, t, Pseudo::Before, &own, &State::default()).unwrap();
    assert_eq!((before.color, before.content.as_deref().unwrap().len()), (LIME, 2));
    assert!(c.pseudo(&doc, t, Pseudo::After, &own, &State::default()).is_none());
    let ul = doc.parent(t).unwrap();
    let parent = Rc::new(Style::default());
    let styles: Vec<_> = doc.children(ul).map(|li| c.style(&doc, li, Some(&parent), &State::default())).collect();
    assert!(styles.windows(2).all(|w| Rc::ptr_eq(&w[0], &w[1])), "takie same elementy mają wspólny styl");
}

#[test]
fn zapytania_o_media() {
    let vp = (1000.0, 500.0);
    for q in [
        "", "all", "screen and (min-width: 1000px)", "print, screen", "not print", "(500px < width <= 1000px)", "(width >= 62.5em)", "(orientation:landscape)",
        "(prefers-color-scheme: light)", "(hover)", "(hover: hover) and (pointer: fine)", "not all and (max-width: 500px)", "(aspect-ratio: 2/1)",
        "only screen and (-webkit-max-device-pixel-ratio: 1.5)", "((min-width: 1px) and (not (max-width: 2px)))",
    ] {
        assert!(media(q, vp), "{q}");
    }
    for q in ["print", "(max-width: 999px)", "screen and (width < 1000px)", "(prefers-color-scheme: dark)", "(foo: bar)", "not screen", "(min-resolution: 2dppx)"] {
        assert!(!media(q, vp), "{q}");
    }
    assert!(supports("(display: flex) and (not (display: foo))") && supports("selector(:has(a))") && !supports("(foo: bar)"));
    // What stands still isn't claimed to move with scrolling.
    assert!(supports("(animation-timeline: auto)") && !supports("(animation-timeline: view())"));
}

#[test]
fn reach_of_states() {
    let html = "<div id=menu class=m><a id=a href=x>x</a><ul><li id=li>y</li></ul></div><input id=c type=checkbox><p id=p>z</p>";
    let css = ".m:hover li{color:red} a:hover{color:red} a:not(:hover){color:lime} :checked + p{color:red} .x:hover li{color:red} body:has(:checked) li{color:red}";
    let (_, c, mut doc, _) = style_in(&format!("{html}<i id=t>"), &[css]);
    let id = |doc: &Document, v: &str| doc.descendants(NodeId::ROOT).find(|&n| doc.attr(n, "id") == Some(v)).unwrap();
    let [menu, a, li, check, p] = ["menu", "a", "li", "c", "p"].map(|v| id(&doc, v));
    let changed = |before: Vec<StateHit>, after: Vec<StateHit>| {
        let one_side = |x: &[StateHit], y: &[StateHit]| x.iter().filter(|h| !y.contains(h)).map(|h| h.2).collect::<Vec<_>>();
        let mut out = [one_side(&before, &after), one_side(&after, &before)].concat();
        out.sort_by_key(|n| n.index());
        out.dedup();
        out
    };
    let (off, on) = (State::default(), State { hover: Some(a), ..State::default() });
    let touched = [menu, a];
    assert_eq!(changed(c.dynamic_hits(stir::HOVER, &doc, &touched, &off), c.dynamic_hits(stir::HOVER, &doc, &touched, &on)), [a, li]);
    assert!(c.dynamic_hits(stir::FOCUS, &doc, &touched, &on).is_empty(), "nothing here depends on focus");
    let before = c.dynamic_hits(stir::VALUE, &doc, &[check], &off);
    doc.set_checked(check, true);
    assert_eq!(changed(before, c.dynamic_hits(stir::VALUE, &doc, &[check], &off)), [li, p]);
}

#[test]
fn svg_i_maski() {
    let s = style("<svg width=10 fill=red stroke-width=3 font-size=20><g id=t stroke='url(#a) blue' width=5 stroke-dasharray='1,2 3'>", "g { fill: currentColor; stroke-width: 2 }");
    assert_eq!((&s.rare.fill, &s.rare.stroke_width, s.font_size), (&Fill::Paint(Paint::Current), &Len::px(2.0), 20.0));
    assert_eq!(s.rare.stroke, Fill::Url("a".into(), Some(Paint::Color(Color::rgb(0, 0, 255)))));
    assert_eq!((s.rare.dashes.as_ref().unwrap().len(), &s.width), (3, &Size::Auto));
    // Atrybut jest słabszy od arkusza, a rozmiar w pikselach ma tylko zewnętrzny `<svg>`.
    let s = style("<svg id=t width=10 height=50% fill=red>", "svg { fill: lime }");
    assert_eq!((px(&s.width), px(&s.height), &s.rare.fill), (10.0, 50.0, &Fill::Paint(Paint::Color(LIME))));

    let s = style("<i id=t>", "i { -webkit-mask: url(a.svg) center / contain no-repeat, linear-gradient(#000 0 0) content-box exclude }");
    let r = &s.rare;
    assert_eq!(r.mask_image.as_ref().unwrap()[0], Image::Url("a.svg".into()));
    assert_eq!((r.mask_size.as_ref().unwrap()[0].clone(), r.mask_repeat.as_ref().unwrap()[0]), (BgSize::Contain, (Repeat::No, Repeat::No)));
    assert_eq!((r.mask_clip.as_ref().unwrap()[1], r.mask_composite.as_ref().unwrap()[1]), (Some(RefBox::Content), Composite::Exclude));
    let s = style("<i id=t>", "i { mask-image: url(b.svg); mask-size: 1em } #t { mask: none; fill: red; fill: initial }");
    assert_eq!(s.rare, Rc::default(), "powrót do wartości początkowych");
    // Dziecko nie dziedziczy maski, ale dziedziczy wypełnienie.
    let s = style("<div><i id=t>", "div { mask-image: url(b.svg); fill: red }");
    assert_eq!((&s.rare.mask_image, &s.rare.fill), (&None, &Fill::Paint(Paint::Color(RED))));
}

/// `em` w `line-height` to pismo elementu, także gdy `font-size` stoi dalej. Skrót `font` zeruje tylko wcześniejsze wartości.
#[test]
fn wysokosc_wiersza() {
    let lh = |css: &str| style("<p id=t>", css).line_height.clone();
    assert_eq!(lh("p { line-height: 1.5em } #t { font-size: 10px }"), LineHeight::Px(15.0));
    assert_eq!(lh("p { line-height: 3; font: 10px/2em serif }"), LineHeight::Px(20.0));
    assert_eq!(lh("p { line-height: 3; font: 10px serif }"), LineHeight::Normal);
    assert_eq!(lh("p { font: 10px serif; line-height: 3 }"), LineHeight::Number(3.0));
    assert_eq!(lh("p { line-height: 3; font: błąd }"), LineHeight::Number(3.0));
}

#[test]
fn jezyk() {
    let lang = |html: &str| style(html, "").locale.as_deref().map(str::to_owned);
    assert_eq!(lang("<div lang=ar><p><b id=t>x</b></p></div>").as_deref(), Some("ar"), "język się dziedziczy");
    assert_eq!(lang("<div lang=ar><p lang=pl id=t>x</p></div>").as_deref(), Some("pl"));
    assert_eq!(lang("<div lang=ar><p lang='' id=t>x</p></div>"), None, "pusty oznacza nieznany");
    assert_eq!(lang("<p id=t>x</p>"), None);
}

#[test]
fn cechy_fontu() {
    let of = |css: &str| {
        let s = style("<div><p id=t>x</p></div>", &format!("div{{{css}}}"));
        s.font_features.iter().flat_map(|l| l.iter()).map(|f| format!("{}{}", String::from_utf8_lossy(&f.0.to_be_bytes()), f.1)).collect::<Vec<_>>().join(" ")
    };
    assert_eq!(of("color:red"), "");
    assert_eq!(of("font-variant-numeric:tabular-nums slashed-zero"), "tnum1 zero1", "cechy się dziedziczą");
    assert_eq!(of("font-variant-numeric:tabular-nums proportional-nums"), "", "dwa słowa z jednej grupy to błąd");
    assert_eq!(of("font-variant-numeric:sub"), "", "słowo z innej podwłaściwości to błąd");
    assert_eq!(of("font-kerning:none;font-variant:no-common-ligatures ordinal"), "kern0 liga0 clig0 ordn1");
    assert_eq!(of("font-feature-settings:'ss01', \"cv02\" 3, 'liga' off, 'ss01' 0"), "cv023 liga0 ss010");
    assert_eq!(of("font-feature-settings:'ss1'"), "");
    assert_eq!(of("font-feature-settings:'tnum';font:16px Arial"), "", "skrót `font` przywraca wartości początkowe");
    assert_eq!(of("letter-spacing:1px;font-feature-settings:'liga'"), "liga0 clig0 dlig0 hlig0 calt0 liga1", "autor ma ostatnie słowo");
    assert_eq!(of("letter-spacing:0"), "");

    // Nazwane odmiany znaków. Każda rodzina ma własne nazwy, a liczy się pierwsza, która je podaje.
    let named = |css: &str| {
        let rules = "@font-feature-values 'Inter', B { @styleset { ladne: 2 14; } @character-variant { a: 3 2; b: 5 } @swash { x: 1 } } @font-feature-values C { @styleset { ladne: 7 } }";
        of(&format!("font-family:A,inter,C;{css}}}{rules} x{{"))
    };
    assert_eq!(named("font-variant-alternates:styleset(ladne)"), "ss021 ss141");
    assert_eq!(named("font-variant-alternates:historical-forms;font-variant-alternates:initial"), "");
    assert_eq!(named("font-variant-alternates:character-variant(a, b) historical-forms swash(x)"), "hist1 cv032 cv051 swsh1");
    assert_eq!(named("font-variant-alternates:styleset(inne)"), "");
    assert_eq!(named("font-variant-alternates:styleset(ladne) styleset(ladne)"), "", "powtórzona funkcja to błąd");
    assert_eq!(named("font-variant-alternates:styleset(ladne);font-variant:normal"), "");
    assert_eq!(named("font-variant-alternates:styleset(ladne);font-family:Z,C"), "ss071");

    let s = style("<p id=t>x</p>", "p{font:italic small-caps 600 condensed 16px/1.5 Arial;font-variation-settings:'opsz' 20,'wght' 1.5e2;font-synthesis:style}");
    assert_eq!((s.font_stretch, s.font_weight, s.italic), (75.0, 600, true));
    assert_eq!(s.rare.variant_caps.as_ref().map(|l| l.len()), Some(1));
    assert_eq!(s.rare.variation_settings.as_ref().map(|l| l.iter().map(|v| v.1).collect::<Vec<_>>()), Some(vec![20.0, 150.0]));
    assert_eq!(s.rare.synthesis, [false, true, false]);
    assert_eq!(style("<p id=t>x</p>", "p{font-width:62.5%}").font_stretch, 62.5);
    assert!(!style("<p id=t>x</p>", "p{font-style:oblique 0deg}").italic);
    // Zmiana cech fontu wymaga nowego układu, a ta sama wartość nie.
    let (a, b) = (style("<p id=t>x</p>", "p{font-variation-settings:'wght' 300}"), style("<p id=t>x</p>", "p{font-variation-settings:'wght' 301}"));
    assert!(!a.same_layout(&b) && a.same_layout(&a.clone()));
}

#[test]
fn rozmiar_pisma_o_stalej_szerokosci() {
    let size = |css: &str| style("<div><code id=t>x</code></div>", &format!("code{{font-family:monospace}}{css}")).font_size;
    assert_eq!(size(""), 13.0);
    assert_eq!(size("div{font-size:2em}"), 26.0, "rozmiar względny nadal liczy się od domyślnego");
    // Autor podał rozmiar w pikselach, więc go nie zmniejszamy, także u potomków.
    assert_eq!(size("div{font-size:16px}"), 16.0);
    assert_eq!(size("div{font-size:1rem}"), 16.0);
    assert_eq!(size("div{font:16px system-ui}code{font-size:.5em}"), 8.0);
    assert_eq!(size("div{font-size:16px}code{font-size:medium}"), 13.0);
    assert_eq!(style("<pre><b id=t>x</b></pre>", "b{font-family:serif}").font_size, 16.0);
}

#[test]
fn jednostki_z_fontu() {
    let html = "<div><p id=t>x</p></div>";
    let css = ":root{font-size:10px}div{font-size:20px}#t{--w:3CH;font-size:2ex;width:var(--w);height:calc(1cap + 1px);margin-left:2rch;margin-top:1.5em}";
    let (_, mut c, doc, t) = style_in(html, &[css]);
    let measured = Rc::new(RefCell::new(Vec::new()));
    let log = measured.clone();
    c.measure = Some(Rc::new(move |s: &Style| {
        let em = s.font_size;
        log.borrow_mut().push(em);
        FontUnits { ex: em * 0.4, ch: em * 0.6, cap: em * 0.75, ic: em, lh: em * 1.5, base: em }
    }));
    c.forget();
    let div = doc.parent(t).unwrap();
    let parent = c.style(&doc, div, None, &State::default());
    assert!(measured.borrow().is_empty(), "krój mierzymy dopiero, gdy styl używa takiej jednostki");
    let s = c.style(&doc, t, Some(&parent), &State::default());
    let near = |a: f32, b: f32| assert!((a - b).abs() < 0.01, "{a} zamiast {b}");
    near(s.font_size, 16.0); // W `font-size` liczy się krój rodzica.
    near(px(&s.width), 16.0 * 0.6 * 3.0);
    near(px(&s.height), 16.0 * 0.75 + 1.0);
    near(px(&s.margin_left), 20.0 * 0.6 * 2.0);
    near(px(&s.margin_top), 24.0);
    assert_eq!(*measured.borrow(), [20.0, 20.0, 16.0, 20.0], "po jednym pomiarze dla fontu i dla reszty");
    // Bez dostępu do fontów liczą się typowe proporcje.
    near(px(&style("<p id=t>x</p>", "p{font-size:20px;width:3ch}").width), 30.0);
}

#[test]
fn kolejnosc_wartosci_zaleznych() {
    // Kolor, `color-scheme` i `line-height` działają w innych właściwościach bez względu na kolejność w regule.
    let s = style("<p id=t>", "p { background-color: color-mix(in srgb, currentColor, white); height: 2lh; line-height: 30px; color: #000 }");
    assert_eq!(s.bg_color.resolve(s.color), Color::rgb(128, 128, 128));
    let s = style("<p id=t>", "p { background-color: light-dark(#fff, #123); color-scheme: dark }");
    assert_eq!(s.bg_color, Paint::Color(Color::rgb(0x11, 0x22, 0x33)));
}

#[test]
fn gradienty() {
    let stops = |v: &str| {
        let s = style("<p id=t>", &format!("p{{color:#f00;background:linear-gradient({v})}}"));
        let Some([Image::Gradient(g)]) = s.rare.bg_image.as_deref() else { panic!("{v}") };
        g.stops.iter().map(|s| s.0).collect::<Vec<_>>()
    };
    assert_eq!(stops("currentcolor,#00f")[0], Some(Paint::Current));
    // Pełne koło barw, także między takimi samymi kolorami.
    let wheel = stops("in hsl longer hue,red,red");
    assert_eq!((wheel.len(), wheel[24]), (73, Some(Paint::Color(Color { r: 0, g: 255, b: 0, a: 255 }))));
    let stops = |css: &str| {
        let s = style("<p id=t>", &format!("p {{ background-image: {css} }}"));
        match s.rare.bg_image.as_ref().map(|l| &l[0]) {
            Some(rf_css::style::Image::Gradient(g)) => g.stops.len(),
            _ => 0,
        }
    };
    assert_eq!(stops("linear-gradient(red, blue)"), 2);
    assert_eq!(stops("linear-gradient(red, 20%, blue)"), 3);
    // Mieszanie w innej przestrzeni przybliżają punkty pośrednie.
    assert!(stops("linear-gradient(to right in oklch longer hue, red, blue)") > 10);
    assert!(stops("linear-gradient(oklch(.7 .2 30), blue)") > 10);
    for bad in ["linear-gradient(red, 20%)", "linear-gradient(20%, red)", "linear-gradient(to, red, blue)", "linear-gradient(in nic, red, blue)"] {
        assert_eq!(stops(bad), 0, "{bad}");
    }
}

#[test]
fn zapytania_o_kontener() {
    use rf_css::Container;
    let css = ".c { container: karta / inline-size } p { color: #f00; width: 50cqw }
        @container (min-width: 300px) { p { color: #0f0 } }
        @container inny (min-width: 1px) { p { color: #00f } }
        @container karta (width < 100px) or (width > 390px) { p { height: 7px } }
        @container style(--t: a) { p { opacity: .5 } }";
    let (_, mut c, doc, t) = style_in("<div class=c style='--t:a'><p id=t>", &[css]);
    let div = doc.parent(t).unwrap();
    let chain: Vec<NodeId> = [doc.parent(doc.parent(div).unwrap()).unwrap(), doc.parent(div).unwrap(), div, t].into();
    let mut at = |w: f32| {
        let run = |c: &mut Cascade| chain.iter().fold(Vec::<Rc<Style>>::new(), |mut v, &n| {
            v.push(c.style(&doc, n, v.last(), &State::default()));
            v
        });
        let styles = run(&mut c);
        c.containers.insert(div, Container { size: (w, 10.0), style: styles[2].clone() });
        c.forget();
        run(&mut c).pop().unwrap()
    };
    let s = at(400.0);
    assert_eq!((s.color, px(&s.width), px(&s.height), s.opacity), (LIME, 200.0, 7.0, 0.5));
    let s = at(200.0);
    assert_eq!((s.color, px(&s.width), &s.height), (RED, 100.0, &Size::Auto));
}

#[test]
fn zarejestrowane_zmienne() {
    let css = "@property --a { syntax: '<color>'; inherits: false; initial-value: #0f0 }
        @property --b { syntax: '*'; inherits: true; initial-value: 5px }
        div { --a: #f00; --b: 6px } p { color: var(--a); width: var(--b) }";
    let s = style("<div><p id=t>", css);
    assert_eq!((s.color, px(&s.width)), (LIME, 6.0));
    assert_eq!(px(&style("<p id=t>", css).width), 5.0);
    assert_eq!(style("<p id=t style='--a: #f00'>", css).color, RED);
}

/// The same declarations mean another length where the font or the container is different, also for what is inherited.
#[test]
fn registered_lengths_are_computed_where_they_are_set() {
    use rf_css::Container;
    let css = "@property --l { syntax: '<length>'; inherits: true; initial-value: 0px }
        @property --own { syntax: '<length>+'; inherits: false; initial-value: 0px }
        .s { font-size: 10px } .m { font-size: 20px } .c { container-type: inline-size } .z { zoom: 2 }
        .v { --l: 2em; --own: 1em calc(2em + 1px); --text: 2em } .q { --l: 50cqw }
        div, b { width: var(--l) } b { display: block; font-size: 50px; height: var(--text); margin-left: var(--own) }";
    let html = "<div id=t class='v s'><b></b></div><div class='v m'><b></b></div>
        <section class=c><div class=q><b></b></div></section><section class=c><div class=q><b></b></div></section>
        <div class='v s z'><b></b></div>";
    let (_, mut c, doc, t) = style_in(html, &[css]);
    let body = doc.parent(t).unwrap();
    let base = c.style(&doc, body, None, &State::default());
    // The element and its child, whose font is always 50 px.
    let mut pair = |n: NodeId, width: Option<f32>| {
        let (mut at, mut parent) = (n, base.clone());
        if let Some(w) = width {
            parent = c.style(&doc, n, Some(&base), &State::default());
            c.containers.insert(n, Container { size: (w, 10.0), style: parent.clone() });
            at = doc.children(n).next().unwrap();
        }
        let own = c.style(&doc, at, Some(&parent), &State::default());
        let child = c.style(&doc, doc.children(at).next().unwrap(), Some(&own), &State::default());
        (px(&own.width), px(&child.width), own.vars.get("--l").unwrap().to_string(), own.own_vars.as_ref().and_then(|v| v.get("--own")).map(|v| v.to_string()), child.height.clone())
    };
    let boxes: Vec<NodeId> = doc.children(body).filter(|&n| doc.element_name(n).is_some()).collect();
    let text = |s: &str| Some(s.to_owned());
    // A variable that is not registered stays text, so the child counts it from its own font.
    let tall = || Size::Len(Len::px(100.0));
    assert_eq!(pair(boxes[0], None), (20.0, 20.0, "20px".into(), text("10px 21px"), tall()));
    assert_eq!(pair(boxes[1], None), (40.0, 40.0, "40px".into(), text("20px 41px"), tall()));
    assert_eq!(pair(boxes[2], Some(200.0)), (100.0, 100.0, "100px".into(), None, Size::Auto));
    assert_eq!(pair(boxes[3], Some(400.0)), (200.0, 200.0, "200px".into(), None, Size::Auto));
    // `zoom` enlarges the result once, and scripts see the length without it.
    let zoomed = pair(boxes[4], None);
    assert_eq!((zoomed.0, zoomed.1, &*zoomed.2), (40.0, 40.0, "20px"));
}

#[test]
fn zasieg_scope() {
    let css = "@scope (.a) to (.b) { p { color: #0f0 } :scope { width: 5px } }";
    assert_eq!(style("<div class=a><p id=t>", css).color, LIME);
    assert_eq!(style("<div class=a><div class=b><p id=t>", css).color, Color::BLACK);
    assert_eq!(style("<p id=t>", css).color, Color::BLACK);
    assert_eq!(px(&style("<div class=a id=t>", css).width), 5.0);
}

#[test]
fn liczenie_wybranego_rodzenstwa() {
    let css = ":nth-child(2 of .q) { color: #0f0 }";
    assert_eq!(style("<i class=q>1</i><i>2</i><i class=q id=t>", css).color, LIME);
    assert_eq!(style("<i class=q>1</i><i id=t>2</i><i class=q>", css).color, Color::BLACK);
}

#[test]
fn import_z_warstwa() {
    let s = Sheet::parse("@layer a, b; @import url(x.css) layer(a) supports(display: grid) (min-width: 1px); @import 'y.css';".into());
    assert_eq!(s.imports[0].0, "x.css");
    assert_eq!(s.imports[0].1, "@layer a,b;@layer a{@supports (display: grid){@media (min-width: 1px){");
}

#[test]
fn prefiksy_mozilli_sa_nieznane() {
    let css = "@supports (-moz-appearance: none) { p { color: #f00 } } @supports font-format(woff2) { p { width: 1px } }";
    let s = style("<p id=t>", css);
    assert_eq!((s.color, px(&s.width)), (Color::BLACK, 1.0));
}

#[test]
fn efekty_i_ksztalty() {
    use rf_css::style::{ClipPath, Figure, Filter};
    let r = |css: &str| style("<p id=t>", &format!("p {{ {css} }}")).rare.clone();
    // Odcięcie wnętrza nie działa na wiersz tabeli ani na tekst.
    assert!(r("contain: layout").contain.layout && !r("contain: layout; display: table-row").contain.layout && !r("contain: paint; display: inline").contain.paint);
    // Funkcje zostają osobno, bo przejście miesza je parami. Łączy je dopiero malowanie.
    assert_eq!(r("filter: grayscale(1) invert(1) blur(2px)").filter.as_ref().unwrap().len(), 3);
    assert!(r("filter: blur(-1px)").filter.is_none() && r("filter: nic(1)").filter.is_none());
    let shape = |css: &str| match r(css).clip_path.as_deref() {
        Some(ClipPath::Shape(f, _)) => f.clone(),
        _ => None,
    };
    assert_eq!(shape("clip-path: xywh(10px 20px 30px 40px)"), shape("clip-path: rect(20px 40px 60px 10px)"));
    assert!(matches!(shape("clip-path: polygon(evenodd, 0 0, 1px 1px)"), Some(Figure::Polygon { even_odd: true, .. })));
    assert!(r("clip-path: polygon(0 0, 1px)").clip_path.is_none());
    let b = r("border-image: url(a.png) 30% fill / 2 / 5px round").border_image.clone().unwrap();
    assert!(b.fill && b.slice[0] == Len::pct(0.3));
    assert!(matches!(r("filter: hue-rotate(90deg)").filter.as_deref(), Some([Filter::Tint(_, 90.0)])));
    // Skrót `border` zeruje obraz ramki.
    assert!(r("border-image: url(a.png) 1; border: 1px solid").border_image.is_none());
}

/// Styl elementu o identyfikatorze `t` w dokumencie z cieniami. `lime` oznacza, że wygrała właściwa reguła.
#[test]
fn style_w_cieniu() {
    let color = |page: &str, inside: &str, light: &str, shadow: &str| {
        let doc = rf_html::parse(&format!("<!doctype html><x-a id=h class=k><template shadowrootmode=open>{shadow}</template>{light}</x-a>"));
        let sheet = |s: &str| vec![Rc::new(Sheet::parse(s.to_owned()))];
        let mut c = Cascade::new(sheet(page), (1000.0, 800.0), doc.quirks);
        let host = doc.all_descendants(NodeId::ROOT).find(|&n| doc.shadow(n).is_some()).unwrap();
        c.add_shadow(doc.shadow(host).unwrap(), sheet(inside));
        let t = doc.all_descendants(NodeId::ROOT).find(|&n| doc.attr(n, "id") == Some("t")).unwrap_or(host);
        let mut chain: Vec<NodeId> = [t].into_iter().chain(doc.flat_ancestors(t)).filter(|&n| n != NodeId::ROOT).collect();
        chain.reverse();
        let mut style: Option<Rc<Style>> = None;
        for n in chain {
            style = Some(c.style(&doc, n, style.as_ref(), &State::default()));
        }
        style.unwrap().color
    };
    let deep = "<p id=t class=c part='a b'></p>";
    let cases = [
        // Style nie przeciekają w żadną stronę, ale dziedziczą się przez granicę.
        ("p { color: red }", "p { color: lime }", "", deep),
        ("p { color: lime }", "p { color: red }", "<p id=t>", "<slot></slot>"),
        ("x-a { color: lime }", "", "", deep),
        ("", "slot { color: lime }", "<p id=t>", "<slot></slot>"),
        // Gospodarz.
        ("", ":host { color: lime }", "", ""),
        ("", ":host(.k) { color: lime } :host(.z), x-a, .k, :host.k { color: red }", "", ""),
        ("x-a { color: lime }", ":host { color: red }", "", ""),
        ("x-a { color: red !important }", ":host { color: lime !important }", "", ""),
        ("", ":host(.k) .c { color: lime } .k .c { color: red } :host(.z) > .c { color: red }", "", deep),
        ("", ":host { > .c { color: lime } }", "", deep),
        ("", ":host-context(body) .c { color: lime } :host-context(ul) .c { color: red }", "", deep),
        (":host, :host p { color: red }", "p { color: lime }", "", deep),
        ("", ":host:has(.c) p { color: lime } :host:has(b) p, :host(:has(.c)) p { color: red }", "", deep),
        // Treść w slocie.
        ("", ":has-slotted { color: lime } slot[name]:has-slotted { color: red }", "<p id=t>", "<slot name=a></slot><slot></slot>"),
        ("", "slot::slotted(.c) { color: lime } ::slotted(b), .c { color: red }", "<p id=t class=c>", "<slot></slot>"),
        ("p { color: lime }", "::slotted(p) { color: red }", "<p id=t>", "<slot></slot>"),
        ("", "[name=a]::slotted(*) { color: red } [name=b]::slotted(*) { color: lime }", "<p id=t slot=b>", "<slot name=a></slot><slot name=b></slot>"),
        // Części udostępnione na zewnątrz.
        ("x-a::part(a) { color: lime }", "#t { color: red }", "", deep),
        ("x-a::part(a b) { color: lime } x-a::part(c), .z::part(a) { color: red }", "", "", deep),
    ];
    for (i, (page, inside, light, shadow)) in cases.into_iter().enumerate() {
        assert_eq!(color(page, inside, light, shadow), LIME, "przypadek {i}");
    }
}

#[test]
fn linie_i_zawijanie_tekstu() {
    use rf_css::style::{LineStyle, Thickness, WhiteSpace, WrapStyle};
    let s = style("<p id=t>", "p { font-size: 20px; text-decoration: wavy underline .1em #f00; text-underline-offset: 25% }");
    assert_eq!((s.decoration_style, s.decoration_thickness, s.rare.underline_offset), (LineStyle::Wavy, Thickness::Px(2.0), Some(5.0)));
    let s = style("<div><p id=t>", "div { text-wrap: nowrap balance } p { text-wrap-mode: wrap }");
    assert_eq!((s.white_space, s.rare.wrap_style), (WhiteSpace::Normal, WrapStyle::Balance));
    // Po tym Tailwind poznaje stare Safari i włącza zapasowe style.
    let s = style("<p id=t>", "@supports (-webkit-hyphens: none) { p { color: #f00 } }");
    assert_eq!(s.color, Color::BLACK);
}

#[test]
fn zmienne_z_bledami() {
    let green = |css: &str| assert_eq!(style("<p id=t>", css).color, Color::rgb(0, 128, 0), "{css}");
    // Błędne odwołanie unieważnia deklarację już przy czytaniu arkusza.
    green("p { --a: green; --a: var(--b,!); color: var(--a) }");
    green("p { color: green; color: var(--a) !important !important }");
    green("p { --\\61: green; color: VAR( --a ) }");
    green("p { --w-1\\/2: green; color: var(--w-1\\/2) }");
    // Zmiennej z cyklu nie ratuje jej własna wartość zapasowa.
    green("p { --a: var(--a, red); color: var(--a, green) }");
    green("p { --a: var(--b, red); --b: var(--a, red); color: var(--b, green) }");
    // Słowo kluczowe z wartości zapasowej działa jak wpisane wprost.
    assert_eq!(style("<div style='color:red'><p id=t>", "p { color: var(--x, initial) }").color, Color::BLACK);
    assert!(supports("(color: var(--a)) and (not (color: var(--a,;)))") && !supports("(--: a)"));
}

#[test]
fn cofanie_warstwy() {
    let green = |css: &str| assert_eq!(style("<p id=t>", css).color, Color::rgb(0, 128, 0), "{css}");
    green("@layer { p { color: green } } @layer { p { color: red; color: revert-layer } }");
    green("@layer { p { color: green } } p { color: red } p { all: revert-layer }");
    green("@layer { p { --a: green } } p { --a: red; --a: revert-layer; color: var(--a) }");
    green("@layer a { p { color: green } } @layer b { p { color: red; color: revert-layer } } @layer c { p { color: blue; color: revert-layer } }");
}

#[test]
fn selektory_szczegolne() {
    let hit = |html: &str, sel: &str| style(html, &format!("{sel} {{ z-index: 7 }}")).z_index == Some(7);
    assert!(hit("<div lang=fr-Latn-FR><p id=t>", ":lang('*-FR')") && hit("<p id=t lang=fr-CH>", ":lang(de, fr)"));
    assert!(!hit("<p id=t lang=fr-x-foobar>", ":lang('fr-foobar')") && !hit("<p id=t lang=0>", ":lang(0)"));
    assert!(hit("<div></div><p id=t class=a>", "p:nth-child(1 of.a)") && !hit("<p id=t>", "p:nth-child(1 n)"));
    assert!(hit("<details open id=t>", ":open") && hit("<input id=t>", ":optional:read-write") && hit("<p id=t>", ":read-only"));
    assert!(hit("<p id=t data-x>", "[ |data-x ]"));
    // W argumencie pseudoklasy nie ma domyślnego `&`, a pseudoelement nie jest elementem.
    assert!(!hit("<p id=t class='a b'>", ".a { &:not(.b) { z-index: 7 } } .c"));
    assert!(!hit("<p><b id=t>", "p::before { & b { z-index: 7 } } .c"));
}

#[test]
fn wybor_z_image_set() {
    let url = |v: &str| match style("<p id=t>", &format!("p {{ background-image: {v} }}")).rare.bg_image.as_deref() {
        Some([Image::Url(u)]) => u.to_string(),
        i => format!("{i:?}"),
    };
    assert_eq!(url("image-set(url(b) 2x, 'a' 1x)"), "a");
    assert_eq!(url("image-set('a' 0.5x, 'b' 192dpi)"), "b");
    assert_eq!(url("image-set('a' type('image/avif'), 'b' type('image/png'))"), "b");
}

#[test]
fn znaczniki_list() {
    let s = style("<ul><li id=t>x", "ul { list-style: '→ ' inside } li { color: red }");
    assert_eq!((s.rare.numbering.clone(), s.list_inside), (Some(Numbering::Text("→ ".into())), true));
    assert_eq!(style("<ul><li id=t>x", "ul { list-style: '→ ' } li { list-style-type: square }").rare.numbering, None);
}

#[test]
fn pozycje() {
    let of = |v: &str| style("<p id=t>", &format!("p{{object-position:1px 2px;object-position:{v}}}")).object_position.clone();
    let (px, pct) = (Len::px, Len::pct);
    assert_eq!(of("top left"), (pct(0.0), pct(0.0)));
    assert_eq!(of("center left"), (pct(0.0), pct(0.5)));
    assert_eq!(of("bottom"), (pct(0.5), pct(1.0)));
    assert_eq!(of("5px"), (px(5.0), pct(0.5)));
    assert_eq!(of("top 4px left 3px"), (px(3.0), px(4.0)));
    // Druga oś dwa razy, zła kolejność albo za dużo członów unieważnia deklarację.
    for bad in ["top 10px", "10px left", "top top", "left right", "1px 2px 3px"] {
        assert_eq!(of(bad), (px(1.0), px(2.0)), "{bad}");
    }
    // Trzeci człon punktu odniesienia to głębokość.
    assert_eq!(style("<p id=t>", "p{transform-origin:10px 20px 5px}").transform_origin, Some((px(10.0), px(20.0), 5.0)));
}

#[test]
fn blok_konczy_nawias_do_pary() {
    let color = |css: &str| style("<p id=t>", css).color;
    let green = Color::rgb(0, 128, 0);
    assert_eq!(color("p{color:var(--a);--a:green;--a:red);}"), green);
    assert_eq!(color("p{color:red];color:green}"), green);
    assert_eq!(color("p{color:green}q{x:[ } ];}"), green);
}

#[test]
fn natywny_wyglad_kontrolki() {
    let native = |css: &str| style("<button id=t>", css).native;
    assert!(native("") && native("button{color:red}") && !native("button{appearance:none}"));
    // Dawna nazwa wyłącza wygląd tylko listy wyboru, a `none` działa tak samo jak własna ramka.
    assert!(native("button{appearance:menulist-button}"));
    let rim = |css: &str| style("<button id=t>", css).css("border-top-color");
    assert_eq!(rim("button{appearance:none}"), rim("button{background:white}"));
    assert_ne!(rim("button{appearance:none}"), rim(""));

    // `getComputedStyle` podaje wartości z arkusza, a tryb `plain` nie zostaje w pamięci podręcznej.
    let (seen, mut cascade, doc, n) = style_in("<button id=t>", &[]);
    let parent = Rc::new(Style::default());
    cascade.plain = true;
    let plain = cascade.style(&doc, n, Some(&parent), &State::default());
    cascade.plain = false;
    let again = cascade.style(&doc, n, Some(&parent), &State::default());
    assert_ne!(plain.css("border-block-start-color"), seen.css("border-block-start-color"));
    assert_eq!(again.css("border-top-color"), seen.css("border-top-color"));

    let s = style("<p id=t>", "p{outline:4px solid;outline-offset:inset}");
    assert_eq!(s.outline_offset, -4.0);
}

#[test]
fn style_zostaja_miedzy_przeliczeniami() {
    let (_, mut c, doc, t) = style_in("<div><p id=t>x</p></div>", &["div{--a:red}p{color:var(--a);width:2ch}"]);
    c.measure = Some(Rc::new(|s: &Style| FontUnits { ex: 1.0, ch: s.font_size, cap: 1.0, ic: 1.0, lh: 1.0, base: 1.0 }));
    let div = doc.parent(t).unwrap();
    let run = |c: &mut Cascade| {
        let parent = c.style(&doc, div, None, &State::default());
        c.style(&doc, t, Some(&parent), &State::default())
    };
    let first = run(&mut c);
    c.forget();
    // Niezmieniony element dostaje ten sam obiekt, a nie jego kopię.
    assert!(Rc::ptr_eq(&first, &run(&mut c)));
    // Nowy font zmienia tylko style, które pytały o jego wymiary.
    let above = c.style(&doc, div, None, &State::default());
    c.fonts_changed();
    assert!(Rc::ptr_eq(&above, &c.style(&doc, div, None, &State::default())));
    assert!(!Rc::ptr_eq(&first, &run(&mut c)));
    // Porzucone style nie zbierają się bez końca.
    for i in 0..2000 {
        let odd = Rc::new(Style { font_size: i as f32, ..Style::default() });
        c.style(&doc, t, Some(&odd), &State::default());
        c.forget();
    }
    assert!(c.shared_styles() < 200, "{}", c.shared_styles());
}

/// Above an element that sets its own colour, the colour changes all the time. The element keeps its style, because it comes
/// out the same, and must not keep all the styles that its parent ever had.
#[test]
fn old_styles_of_a_parent_do_not_pile_up() {
    let (first, mut c, doc, t) = style_in("<div><p id=t>x</p></div>", &["p{color:red}"]);
    c.known = Some(Default::default());
    let mut kept = first;
    for i in 0..2000 {
        let above = Rc::new(Style { color: Color::rgb((i % 256) as u8, (i / 256) as u8, 9), ..Style::default() });
        let new = c.style(&doc, t, Some(&above), &State::default());
        assert!(i == 0 || Rc::ptr_eq(&new, &kept));
        kept = new;
        c.forget();
    }
    assert!(c.shared_styles() < 200, "{}", c.shared_styles());
}

/// An animated element has another style in every frame, and so has everything inside it. The old styles of a whole branch
/// hold one another, from the innermost to the outermost.
#[test]
fn old_styles_of_a_branch_do_not_pile_up() {
    let (_, mut c, doc, t) = style_in("<div><div><div><div><div><div id=t>x</div></div></div></div></div></div>", &["div{color:red}"]);
    let mut branch: Vec<NodeId> = std::iter::successors(Some(t), |&n| doc.parent(n)).filter(|&n| doc.is_html(n, "div")).collect();
    branch.reverse();
    for i in 0..5000 {
        let mut above = Rc::new(Style { font_size: i as f32, ..Style::default() });
        for &n in &branch {
            above = c.style(&doc, n, Some(&above), &State::default());
        }
        c.forget();
    }
    assert!(c.shared_styles() < 200, "{}", c.shared_styles());
}

/// Several copies of one parsed sheet mean the same as separate sheets, layers and order included.
#[test]
fn repeated_sheets() {
    let doc = rf_html::parse("<!doctype html><p id=t>x</p>");
    let t = doc.descendants(NodeId::ROOT).find(|&n| doc.attr(n, "id") == Some("t")).unwrap();
    let texts = ["@layer a{p{color:lime;width:1px}} @layer b{p{width:2px!important}} p{height:1px}", "@layer c,a{p{color:red}} @layer c{p{color:red}} p{height:2px}", "@layer b{p{color:blue;width:3px!important}}"];
    for order in [&[0, 1][..], &[0, 1, 0], &[1, 0, 1], &[0, 2, 0, 1], &[2, 0, 2, 1, 2]] {
        let shared: Vec<Rc<Sheet>> = texts.iter().map(|c| Rc::new(Sheet::parse(c.to_string()))).collect();
        let look = |sheets: Vec<Rc<Sheet>>| {
            let s = Cascade::new(sheets, (1000.0, 800.0), doc.quirks).style(&doc, t, None, &State::default());
            (s.color, px(&s.width), px(&s.height))
        };
        assert_eq!(look(order.iter().map(|&i| shared[i].clone()).collect()), look(order.iter().map(|&i| Rc::new(Sheet::parse(texts[i].into()))).collect()), "{order:?}");
    }
}

#[test]
fn zoom_enlarges_lengths_once() {
    let s = style("<div><p id=t>", "div{zoom:2;font-size:10px;letter-spacing:1px} p{zoom:150%;width:10px;height:50%;margin-left:1em;margin-top:1rem;border-left:solid}");
    assert_eq!((s.font_size, s.letter_gap()), (30.0, 3.0));
    assert_eq!((px(&s.width), px(&s.margin_left), px(&s.margin_top)), (30.0, 30.0, 48.0));
    assert_eq!(s.border_left_width, 9.0);
    let css = |n: &str| s.css(n).unwrap();
    assert_eq!([css("width"), css("font-size"), css("height"), css("border-left-width"), css("zoom")], ["10px", "10px", "50%", "3px", "1.5"]);
    // An explicit `inherit` takes the length of the parent as this element sees it.
    let s = style("<div><p id=t>", "div{padding-left:10px} p{zoom:2;padding-left:inherit}");
    assert_eq!(s.padding_left.resolve(0.0), 20.0);
}

#[test]
fn motion_path() {
    let css = |rule: &str| style("<p id=t>", &format!("p{{{rule}}}")).css("offset").unwrap();
    assert_eq!(css(""), "normal");
    assert_eq!(css("offset: 10px 20px ray(45deg sides contain at 5px 10%) content-box 30% reverse 10deg / 5px 6px"), "10px 20px ray(45deg sides contain at 5px 10%) content-box 30% auto 190deg / 5px 6px");
    assert_eq!(css("offset: circle(5px) 10px"), "circle(5px) 10px");
}

/// A long list of rules without names is sifted once for all children of an element. The children of another one need other rules.
#[test]
fn siblings_share_the_choice_of_rules() {
    let many: String = (0..12).map(|i| format!(".k{i} > * {{ margin-left: {i}px }} .k{i} p {{ margin-right: {i}px }} ")).collect();
    let doc = rf_html::parse("<!doctype html><div class=k3><p></p><p></p><div class=k7><p></p><p></p></div><p></p></div><div class=k11><p></p></div><p></p>");
    let mut c = Cascade::new(vec![Rc::new(Sheet::parse(many))], (1000.0, 800.0), doc.quirks);
    let sides: Vec<_> = doc.descendants(NodeId::ROOT).filter(|&n| doc.is_html(n, "p")).map(|n| c.style(&doc, n, None, &State::default())).map(|s| (px(&s.margin_left), px(&s.margin_right))).collect();
    assert_eq!(sides, [(3., 3.), (3., 3.), (7., 7.), (7., 7.), (3., 3.), (11., 11.), (0., 0.)]);
}

#[test]
fn the_root_element_is_never_inline() {
    for (given, want) in [("inline", Display::Block), ("contents", Display::Block), ("inline-flex", Display::Flex), ("table-cell", Display::Block), ("none", Display::None)] {
        assert_eq!(style("<html id=t>", &format!("html {{ display: {given} }}")).display, want, "{given}");
    }
}

/// What a registered variable can't hold counts as not written, and what it holds is computed once, where it was written.
#[test]
fn registered_variables_are_computed() {
    let css = "@property --c { syntax: '<color>'; inherits: true; initial-value: red }
        @property --n { syntax: '<number>#'; inherits: false; initial-value: 1 }
        @property --l { syntax: '<length> | auto'; inherits: false; initial-value: calc(3px + 1px) }
        @property --bad { syntax: '<length>'; inherits: false; initial-value: 2em }
        @property --t { syntax: '<transform-function>+'; inherits: false }
        @media (width < 1px) { @property --c { syntax: '*'; inherits: true } }
        section { --c: blue; --l: 7px }";
    let get = |own: &str, name: &str| {
        let s = style(&format!("<section><p id=t style='font-size: 20px; {own}'>"), css);
        s.var(name).map(|v| v.to_string())
    };
    let is = |own: &str, name: &str, want: &str| assert_eq!(get(own, name).as_deref(), Some(want), "{own}");
    is("", "--c", "rgb(0, 0, 255)");
    is("--c: 12px", "--c", "rgb(0, 0, 255)");
    is("--c: var(--none)", "--c", "rgb(0, 0, 255)");
    is("--c: initial", "--c", "rgb(255, 0, 0)");
    is("--c: oklch(0.7 0.1 200)", "--c", "oklch(0.7 0.1 200)");
    is("--c: currentcolor", "--c", "currentcolor");
    is("", "--l", "4px");
    is("--l: inherit", "--l", "7px");
    is("--l: blue", "--l", "4px");
    is("--l: auto", "--l", "auto");
    is("--l: calc(1em + 1px)", "--l", "21px");
    is("--a: var(--l); --l: 2em", "--a", "40px");
    is("--n: calc(1 + 2), 5", "--n", "3, 5");
    is("--n: 1 2", "--n", "1");
    is("--t: translateX(calc(2em + 10%)) rotate(5deg)", "--t", "translateX(calc(40px + 10%)) rotate(5deg)");
    is("--bad: any thing", "--bad", "any thing");
    assert_eq!(get("--t: 5px", "--t"), None);
    // The font can't be measured in itself, so the declaration doesn't count.
    let s = style("<section style='font-size: 30px'><p id=t style='--l: 2em; font-size: var(--l); width: var(--l)'>", css);
    assert_eq!((s.font_size, px(&s.width)), (30.0, 60.0));
}
