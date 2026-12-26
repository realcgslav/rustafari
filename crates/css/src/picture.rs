//! Wybór pliku obrazu z `<picture>`, `srcset` i `sizes`.

use crate::{
    sheet::{UNITS, media},
    values::{Cur, Units},
};
use rf_dom::{Document, NodeId};

/// Formaty, które potrafimy pokazać.
pub(crate) const TYPES: [&str; 9] =
    ["image/png", "image/apng", "image/jpeg", "image/jpg", "image/gif", "image/webp", "image/bmp", "image/x-icon", "image/svg+xml"];

#[derive(Debug, PartialEq)]
pub struct Choice<'a> {
    pub url: &'a str,
    /// Ile pikseli pliku przypada na piksel CSS.
    pub density: f32,
    /// Element, którego atrybuty `width` i `height` obowiązują: `<source>` albo sam obraz.
    pub sized: NodeId,
}

/// Whether the page leaves the width of the place to us with `sizes="auto"`, which is allowed for lazy pictures only.
pub fn auto_sized(doc: &Document, img: NodeId) -> bool {
    let attr = |n, a| doc.attr(n, a).unwrap_or_default();
    let sources = doc.parent(img).filter(|&p| doc.is_html(p, "picture")).into_iter().flat_map(|p| doc.children(p));
    attr(img, "loading").eq_ignore_ascii_case("lazy") && doc.is_html(img, "img") && std::iter::once(img).chain(sources).any(|n| auto(attr(n, "sizes")))
}

fn auto(sizes: &str) -> bool {
    sizes.split(',').next().is_some_and(|s| s.trim().eq_ignore_ascii_case("auto"))
}

/// The file for an `<img>` in a window of this size, on a screen of density `screen`. `place` is the width of the picture's
/// place in the layout, for `sizes="auto"`. Until it is known, the rest of `sizes` counts.
pub fn choose(doc: &Document, img: NodeId, viewport: (f32, f32), screen: f32, place: Option<f32>) -> Option<Choice<'_>> {
    let attr = |n, a| doc.attr(n, a).unwrap_or_default().trim();
    // Inne elementy pokazują jeden obraz: podgląd filmu, osadzony plik, przycisk.
    let single = match doc.tag(img).filter(|_| doc.is_html(img, doc.tag(img).unwrap_or_default()))? {
        "img" => None,
        "video" => Some(attr(img, "poster")),
        "embed" => Some(attr(img, "src")),
        "object" => Some(attr(img, "data")),
        "input" if attr(img, "type").eq_ignore_ascii_case("image") => Some(attr(img, "src")),
        _ => return None,
    };
    if let Some(url) = single {
        let kind = attr(img, "type");
        let known = doc.is_html(img, "input") || kind.is_empty() || TYPES.iter().any(|t| t.eq_ignore_ascii_case(kind));
        return (known && !url.is_empty()).then_some(Choice { url, density: 1.0, sized: img });
    }
    let picture = doc.parent(img).filter(|&p| doc.is_html(p, "picture"));
    let sources = picture.into_iter().flat_map(|p| doc.children(p)).take_while(|&n| n != img).filter(|&n| doc.is_html(n, "source"));
    for s in sources {
        let kind = attr(s, "type").split(';').next().unwrap_or_default().trim();
        if (kind.is_empty() || TYPES.iter().any(|t| t.eq_ignore_ascii_case(kind)))
            && media(attr(s, "media"), viewport)
            && let Some((url, density)) = pick(candidates(attr(s, "srcset"), attr(s, "sizes"), viewport, place), screen)
        {
            let own = ["width", "height"].iter().any(|a| doc.attr(s, a).is_some());
            return Some(Choice { url, density, sized: if own { s } else { img } });
        }
    }
    let mut list = candidates(attr(img, "srcset"), attr(img, "sizes"), viewport, place);
    // `src` to wariant dla zwykłego ekranu, ale nie obok wariantów opisanych szerokością.
    let src = attr(img, "src");
    if !src.is_empty() && !list.iter().any(|c| c.wide || c.density == 1.0) {
        list.push(Candidate { url: src, density: 1.0, wide: false });
    }
    pick(list, screen).map(|(url, density)| Choice { url, density, sized: img })
}

struct Candidate<'a> {
    url: &'a str,
    density: f32,
    /// Czy opisuje go szerokość pliku (`800w`).
    wide: bool,
}

fn candidates<'a>(srcset: &'a str, sizes: &str, viewport: (f32, f32), place: Option<f32>) -> Vec<Candidate<'a>> {
    let mut out: Vec<Candidate> = Vec::new();
    let mut width = None;
    let mut rest = srcset;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == ',');
        if rest.is_empty() {
            return out;
        }
        let (url, after) = rest.split_at(rest.find(|c: char| c.is_ascii_whitespace()).unwrap_or(rest.len()));
        // Adres może zawierać przecinki, a kończy go dopiero przecinek przed odstępem.
        let bare = url.trim_end_matches(',');
        let (words, next) = if bare.len() < url.len() { ("", after) } else { after.split_at(top_comma(after).unwrap_or(after.len())) };
        rest = next;
        let mut found = Some((1.0, false));
        for w in words.split_ascii_whitespace() {
            let number = |unit: &str| w.strip_suffix(unit).and_then(|v| v.parse::<f32>().ok()).filter(|v| *v > 0.0 && v.is_finite());
            found = match (number("x"), number("w")) {
                (Some(x), _) => Some((x, false)),
                (_, Some(w)) => Some((w / *width.get_or_insert_with(|| place.filter(|_| auto(sizes)).unwrap_or_else(|| source_size(sizes, viewport))), true)),
                // Wysokość pliku służy tylko temu, by dało się ją podać na przyszłość.
                _ if w.ends_with('h') => found,
                _ => None,
            };
        }
        if let Some((density, wide)) = found
            && !out.iter().any(|c| c.density == density)
        {
            out.push(Candidate { url: bare, density, wide });
        }
    }
}

/// Szerokość z pierwszego pasującego wpisu `sizes`, np. `(min-width: 600px) 50vw, 100vw`.
fn source_size(sizes: &str, viewport: (f32, f32)) -> f32 {
    let mut rest = sizes;
    while !rest.trim().is_empty() {
        let end = top_comma(rest);
        let one = rest[..end.unwrap_or(rest.len())].trim();
        rest = end.map_or("", |e| &rest[e + 1..]);
        // Długość stoi na końcu, a wszystko przed nią to warunek.
        let mut depth = 0;
        let cut = one.char_indices().rev().find(|(_, c)| {
            depth += match c { ')' => 1, '(' => -1, _ => 0 };
            depth == 0 && c.is_ascii_whitespace()
        });
        let (condition, length) = cut.map_or(("", one), |(i, _)| one.split_at(i));
        let mut c = Cur::new(length, Units { viewport, ..UNITS });
        if let Some(px) = c.px().filter(|v| *v >= 0.0 && c.done())
            && media(condition, viewport)
        {
            return px.max(1.0);
        }
    }
    viewport.0.max(1.0)
}

/// Miejsce pierwszego przecinka poza nawiasami.
fn top_comma(s: &str) -> Option<usize> {
    let mut depth = 0i32;
    s.char_indices().find(|(_, c)| {
        depth += match c { '(' => 1, ')' => -1, _ => 0 };
        depth <= 0 && *c == ','
    }).map(|(i, _)| i)
}

/// Najmniejszy plik dość gęsty dla ekranu. Na gęstych ekranach wystarczy, że jest bliżej celu niż następny, tak jak w Chrome.
fn pick(mut list: Vec<Candidate<'_>>, screen: f32) -> Option<(&'_ str, f32)> {
    list.sort_by(|a, b| a.density.total_cmp(&b.density));
    let enough = |i: usize| {
        let (now, next) = (list[i].density, list[i + 1].density);
        next >= screen && !(screen <= 1.0 && screen > now) && screen < (now * next).sqrt()
    };
    let i = (0..list.len().checked_sub(1)?).find(|&i| enough(i) || list[i].density >= screen).unwrap_or(list.len() - 1);
    Some((list[i].url, list[i].density))
}
