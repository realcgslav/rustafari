//! Reguły `@font-face` z arkuszy.

use rf_css::{Sheet, Units, font, lexer::Token, sheet::declarations, values::Cur};
use rf_text::{Display, FontSource, Tune, WebFace};

const UNITS: Units = Units { em: 16.0, rem: 16.0, viewport: (0.0, 0.0) };

pub fn faces<'a>(sheets: impl Iterator<Item = &'a Sheet>, viewport: (f32, f32)) -> Vec<WebFace> {
    sheets.flat_map(|s| s.font_faces(viewport)).filter_map(face).collect()
}

/// Reguła bez nazwy albo bez źródła jest nieważna.
fn face(body: &str) -> Option<WebFace> {
    let mut f = WebFace {
        family: "".into(),
        sources: vec![],
        weight: None,
        upright: true,
        italic: false,
        stretch: None,
        ranges: vec![],
        features: vec![],
        variations: vec![],
        display: Display::Swap,
        tune: Tune::default(),
    };
    for d in declarations(body, 0) {
        let value = d.value.of(body);
        let mut c = Cur::new(value, UNITS);
        // Błędna wartość nie zmienia poprzedniej.
        let _: Option<()> = (|| {
            match d.name.of(body).to_ascii_lowercase().as_str() {
                "font-family" => f.family = name(&mut c)?,
                "src" => f.sources = Some(sources(&mut c)).filter(|s| !s.is_empty())?,
                "font-weight" => f.weight = auto(&mut c, weight)?,
                "font-stretch" | "font-width" => f.stretch = auto(&mut c, font::stretch)?,
                "font-feature-settings" => f.features = settings(&mut c, font::feature_settings)?,
                "font-variation-settings" => f.variations = settings(&mut c, font::variation_settings)?,
                "font-style" => (f.upright, f.italic) = style(&mut c)?,
                "unicode-range" => f.ranges = value.split(',').map(unicode).collect::<Option<_>>()?,
                "font-display" => {
                    f.display = c.one_of(&[
                        ("auto", Display::Swap),
                        ("swap", Display::Swap),
                        ("block", Display::Block),
                        ("fallback", Display::Fallback),
                        ("optional", Display::Optional),
                    ])?
                }
                "size-adjust" => f.tune.size = percent(&mut c)?,
                "ascent-override" => f.tune.ascent = metric(&mut c)?,
                "descent-override" => f.tune.descent = metric(&mut c)?,
                "line-gap-override" => f.tune.line_gap = metric(&mut c)?,
                _ => {}
            }
            Some(())
        })();
    }
    (!f.family.is_empty() && !f.sources.is_empty()).then_some(f)
}

/// Nazwa w cudzysłowie albo kilka słów bez niego.
fn name(c: &mut Cur) -> Option<Box<str>> {
    if let Some(s) = c.string() {
        return Some(s.into());
    }
    let words: Vec<_> = std::iter::from_fn(|| c.ident()).collect();
    (!words.is_empty() && c.done()).then(|| words.join(" ").into())
}

/// Źródła w formatach, które umiemy odczytać. Pozostałych nie warto pobierać.
fn sources(c: &mut Cur) -> Vec<FontSource> {
    const FORMATS: [&str; 9] =
        ["woff2", "woff", "truetype", "opentype", "collection", "woff2-variations", "woff-variations", "truetype-variations", "opentype-variations"];
    const TECHS: [&str; 5] = ["variations", "features-opentype", "color-colrv0", "palettes", "features-graphite"];
    let one = |mut c: Cur| {
        let Some(url) = c.url() else {
            let (f, mut inner) = c.function()?;
            return f.eq_ignore_ascii_case("local").then(|| name(&mut inner)).flatten().map(FontSource::Local);
        };
        while let Some((f, mut inner)) = c.function() {
            let known = if f.eq_ignore_ascii_case("format") { &FORMATS[..] } else { &TECHS[..] };
            let word = inner.string().or_else(|| inner.ident())?;
            known.iter().find(|k| k.eq_ignore_ascii_case(&word))?;
        }
        (c.done() && !url.is_empty()).then(|| FontSource::Url((&*url).into()))
    };
    c.split_commas().into_iter().filter_map(one).collect()
}

/// Jedna wartość albo dwa końce zakresu, w dowolnej kolejności.
fn range<T: PartialOrd + Copy>(c: &mut Cur, one: impl Fn(&mut Cur) -> Option<T>) -> Option<(T, T)> {
    let a = one(c)?;
    let b = if c.done() { a } else { one(c)? };
    c.done().then_some(if a <= b { (a, b) } else { (b, a) })
}

/// `auto` zostawia wybór osiom fontu.
fn auto<T: PartialOrd + Copy>(c: &mut Cur, one: impl Fn(&mut Cur) -> Option<T>) -> Option<Option<(T, T)>> {
    if c.keyword("auto") { c.done().then_some(None) } else { range(c, one).map(Some) }
}

fn weight(c: &mut Cur) -> Option<u16> {
    c.one_of(&[("normal", 400), ("bold", 700)]).or_else(|| c.number().filter(|n| (1.0..=1000.0).contains(n)).map(|n| n as u16))
}

fn settings<T>(c: &mut Cur, parse: impl Fn(&mut Cur) -> Option<Vec<T>>) -> Option<Vec<T>> {
    parse(c).filter(|_| c.done())
}

/// Czy krój nadaje się na pismo proste i czy na pochyłe. `oblique 0deg 10deg` obejmuje oba.
fn style(c: &mut Cur) -> Option<(bool, bool)> {
    let slanted = c.one_of(&[("normal", false), ("italic", true), ("oblique", true)])?;
    let from = c.angle();
    Some((!slanted || from.is_some_and(|a| a == 0.0), slanted))
}

fn percent(c: &mut Cur) -> Option<f32> {
    c.accept(|t| if let Token::Percent(p) = t { Some(p / 100.0) } else { None }).filter(|p| *p >= 0.0)
}

fn metric(c: &mut Cur) -> Option<Option<f32>> {
    if c.keyword("normal") { Some(None) } else { percent(c).map(Some) }
}

/// `U+26`, `U+0-7F` albo `U+4??`.
fn unicode(s: &str) -> Option<(u32, u32)> {
    let s = s.trim();
    let s = s.strip_prefix("U+").or(s.strip_prefix("u+"))?;
    let hex = |s: &str| u32::from_str_radix(s, 16).ok();
    match s.split_once('-') {
        Some((a, b)) => Some((hex(a)?, hex(b)?)),
        None => Some((hex(&s.replace('?', "0"))?, hex(&s.replace('?', "F"))?)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reguly() {
        let css = "@media print{@font-face{font-family:P;src:url(p)}} @font-face{font-family:Bez;font-weight:700}
            @font-face{font-family:'Fira Sans';font-weight:200 900;font-style:oblique 0deg 10deg;font-display:optional;font-stretch:75% 100%;
              src:url(x.eot);src:local('Fira Sans Medium'),local(Fira Sans),url('a.eot?#x') format('embedded-opentype'),url(a.woff2) format(woff2) tech(variations),url(\"a.svg\") format(svg),url(a.ttf);
              unicode-range:U+0-7f, u+4??,U+20AC;font-feature-settings:'ss01', 'cv02' 2;font-variation-settings:'wdth' 80;font-feature-settings:'za długa';ascent-override:90%;size-adjust:107.5%}
            @font-face{font-family:Druga Rodzina;src:url(data:font/woff2;base64,AA==)}";
        let f = faces([Sheet::parse(css.into())].iter(), (800.0, 600.0));
        assert_eq!(f.len(), 2);
        assert_eq!((&*f[0].family, f[0].weight, f[0].upright, f[0].italic, f[0].display), ("Fira Sans", Some((200, 900)), true, true, Display::Optional));
        assert_eq!(f[0].stretch, Some((75.0, 100.0)));
        assert_eq!((&f[0].features[..], &f[0].variations[..]), (&[(font::tag(b"ss01"), 1), (font::tag(b"cv02"), 2)][..], &[(font::tag(b"wdth"), 80.0)][..]));
        let (local, url) = (|s: &str| FontSource::Local(s.into()), |s: &str| FontSource::Url(s.into()));
        assert_eq!(f[0].sources, [local("Fira Sans Medium"), local("Fira Sans"), url("a.woff2"), url("a.ttf")]);
        assert_eq!(f[0].ranges, [(0, 0x7F), (0x400, 0x4FF), (0x20AC, 0x20AC)]);
        assert_eq!(f[0].tune, Tune { size: 1.075, ascent: Some(0.9), ..Tune::default() });
        assert_eq!((&*f[1].family, &f[1].sources[..]), ("Druga Rodzina", &[url("data:font/woff2;base64,AA==")][..]));
    }
}
