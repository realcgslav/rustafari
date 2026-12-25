//! Wybór pliku z `srcset`, `sizes` i `<picture>`.

use rf_css::picture::choose;
use rf_dom::NodeId;

/// Wybrany adres i gęstość w oknie 1000x800.
fn chosen(html: &str, screen: f32) -> (String, f32) {
    let doc = rf_html::parse(html);
    let img = doc.descendants(NodeId::ROOT).find(|&n| doc.is_html(n, "img")).unwrap();
    choose(&doc, img, (1000.0, 800.0), screen, None).map_or(("-".into(), 0.0), |c| (c.url.into(), c.density))
}

#[track_caller]
fn check(html: &str, screen: f32, url: &str, density: f32) {
    let got = chosen(html, screen);
    assert!(got.0 == url && (got.1 - density).abs() < 1e-3, "jest {got:?}, ma być {url} {density}: {html}");
}

#[test]
fn gestosc_ekranu() {
    let img = "<img src=a srcset='b 2x, c 3x'>";
    check(img, 1.0, "a", 1.0);
    check(img, 2.0, "b", 2.0);
    check(img, 3.0, "c", 3.0);
    check(img, 9.0, "c", 3.0);
    check("<img srcset='b, c 2x' src=a>", 1.0, "b", 1.0);
    check("<img src=a>", 2.0, "a", 1.0);
    check("<img srcset=''>", 1.0, "-", 0.0);
    // Przecinek wewnątrz adresu do niego należy, a błędny wpis odpada.
    check("<img srcset='x,y/z 1x,b 2x'>", 1.0, "x,y/z", 1.0);
    check("<img srcset='a, b 2x'>", 2.0, "b", 2.0);
    check("<img src=a srcset='b foo, c 1x'>", 1.0, "c", 1.0);
}

#[test]
fn szerokosc_pliku() {
    let img = |sizes: &str| format!("<img src=a sizes='{sizes}' srcset='s 200w, m 500w, l 1000w, xl 2000w'>");
    check(&img(""), 1.0, "l", 1.0);
    check(&img("400px"), 1.0, "m", 1.25);
    check(&img("400px"), 2.0, "l", 2.5);
    check(&img("(min-width: 2000px) 100vw, (min-width: 900px) 20vw, 50vw"), 1.0, "s", 1.0);
    check(&img("(max-width: 900px) 20vw, calc(100vw - 500px)"), 1.0, "m", 1.0);
    check(&img("(max-width: 900px) 20vw, 5000px"), 1.0, "xl", 0.4);
}

#[test]
fn picture_wybiera_source() {
    check("<picture><source srcset=w media='(min-width: 900px)'><img src=a></picture>", 1.0, "w", 1.0);
    check("<picture><source srcset=w media='(min-width: 1900px)'><img src=a></picture>", 1.0, "a", 1.0);
    check("<picture><source srcset=w type=image/avif><source srcset='v' type='image/webp'><img src=a></picture>", 1.0, "v", 1.0);
    check("<picture><img src=a><source srcset=w></picture>", 1.0, "a", 1.0);
}

#[test]
fn inne_elementy_z_obrazem() {
    let doc = rf_html::parse("<video id=t poster=a.png></video><object id=u data=b.swf type=application/x-shockwave-flash></object>");
    let of = |id: &str| choose(&doc, doc.descendants(NodeId::ROOT).find(|&n| doc.attr(n, "id") == Some(id)).unwrap(), (800.0, 600.0), 1.0, None).map(|c| c.url.to_owned());
    assert_eq!((of("t").as_deref(), of("u")), (Some("a.png"), None));
}
