//! Cechy OpenType i osie fontów zmiennych: `font-variant-*`, `font-feature-settings`, `font-variation-settings`.

use crate::{color::{self, Paint}, sheet, style::Rare, values::Cur};
use std::rc::Rc;

/// Cztery znaki nazwy cechy albo osi, tak jak w pliku fontu.
pub type Tag = u32;
/// Cecha i jej wartość. Zero wyłącza, jeden włącza, a większe liczby wybierają odmianę znaku.
pub type Feature = (Tag, u16);

pub const fn tag(name: &[u8; 4]) -> Tag {
    u32::from_be_bytes(*name)
}

/// Słowo kluczowe, numer grupy, z której wolno wybrać jedno, i cechy, które włącza.
type Keyword = (&'static str, u8, &'static [(&'static [u8; 4], u16)]);

/// Słowa kluczowe podwłaściwości `font-variant` w kolejności ze skrótu.
pub const VARIANTS: [(&str, &[Keyword]); 5] = [
    (
        "font-variant-ligatures",
        &[
            ("common-ligatures", 0, &[(b"liga", 1), (b"clig", 1)]),
            ("no-common-ligatures", 0, &[(b"liga", 0), (b"clig", 0)]),
            ("discretionary-ligatures", 1, &[(b"dlig", 1)]),
            ("no-discretionary-ligatures", 1, &[(b"dlig", 0)]),
            ("historical-ligatures", 2, &[(b"hlig", 1)]),
            ("no-historical-ligatures", 2, &[(b"hlig", 0)]),
            ("contextual", 3, &[(b"calt", 1)]),
            ("no-contextual", 3, &[(b"calt", 0)]),
        ],
    ),
    (
        "font-variant-caps",
        &[
            ("small-caps", 0, &[(b"smcp", 1)]),
            ("all-small-caps", 0, &[(b"smcp", 1), (b"c2sc", 1)]),
            ("petite-caps", 0, &[(b"pcap", 1)]),
            ("all-petite-caps", 0, &[(b"pcap", 1), (b"c2pc", 1)]),
            ("unicase", 0, &[(b"unic", 1)]),
            ("titling-caps", 0, &[(b"titl", 1)]),
        ],
    ),
    (
        "font-variant-numeric",
        &[
            ("lining-nums", 0, &[(b"lnum", 1)]),
            ("oldstyle-nums", 0, &[(b"onum", 1)]),
            ("proportional-nums", 1, &[(b"pnum", 1)]),
            ("tabular-nums", 1, &[(b"tnum", 1)]),
            ("diagonal-fractions", 2, &[(b"frac", 1)]),
            ("stacked-fractions", 2, &[(b"afrc", 1)]),
            ("ordinal", 3, &[(b"ordn", 1)]),
            ("slashed-zero", 4, &[(b"zero", 1)]),
        ],
    ),
    (
        "font-variant-east-asian",
        &[
            ("jis78", 0, &[(b"jp78", 1)]),
            ("jis83", 0, &[(b"jp83", 1)]),
            ("jis90", 0, &[(b"jp90", 1)]),
            ("jis04", 0, &[(b"jp04", 1)]),
            ("simplified", 0, &[(b"smpl", 1)]),
            ("traditional", 0, &[(b"trad", 1)]),
            ("full-width", 1, &[(b"fwid", 1)]),
            ("proportional-width", 1, &[(b"pwid", 1)]),
            ("ruby", 2, &[(b"ruby", 1)]),
        ],
    ),
    ("font-variant-position", &[("sub", 0, &[(b"subs", 1)]), ("super", 0, &[(b"sups", 1)])]),
];

/// Wartość skrótu `font-variant`: cechy każdej podwłaściwości z `VARIANTS`.
pub fn variants(c: &mut Cur) -> Option<[Vec<Feature>; 5]> {
    let mut out: [Vec<Feature>; 5] = Default::default();
    if c.keyword("normal") {
        return Some(out);
    }
    if c.keyword("none") {
        out[0] = no_ligatures();
        return Some(out);
    }
    let mut used = [0u8; 5];
    while !c.done() {
        let (i, &(_, group, features)) =
            c.try_ident(|s| VARIANTS.iter().enumerate().find_map(|(i, p)| Some((i, p.1.iter().find(|k| k.0.eq_ignore_ascii_case(s))?))))?;
        if used[i] & 1 << group != 0 {
            return None;
        }
        used[i] |= 1 << group;
        out[i].extend(features.iter().map(|f| (tag(f.0), f.1)));
    }
    (used != [0; 5]).then_some(out)
}

/// Wartość jednej podwłaściwości o danym numerze.
pub fn variant(c: &mut Cur, i: usize) -> Option<Vec<Feature>> {
    let mut all = variants(&mut c.clone())?;
    let own = std::mem::take(&mut all[i]);
    // Słowa z innych podwłaściwości są tu błędem, a `none` ma sens tylko dla ligatur.
    let ok = all.iter().all(Vec::is_empty) && (!own.is_empty() || c.keyword("normal"));
    while ok && c.ident().is_some() {}
    ok.then_some(own)
}

/// Funkcje `font-variant-alternates`, cecha fontu i czy numer z reguły wchodzi do jej nazwy, np. `ss02`.
const ALTERNATES: [(&str, &[u8; 4], bool); 6] = [
    ("stylistic", b"salt", false),
    ("styleset", b"ss00", true),
    ("character-variant", b"cv00", true),
    ("swash", b"swsh", false),
    ("ornaments", b"ornm", false),
    ("annotation", b"nalt", false),
];

/// Odmiana znaków wybrana nazwą, którą `@font-feature-values` tłumaczy osobno dla każdej rodziny fontów.
#[derive(Clone, PartialEq, Debug)]
pub struct Alternate {
    /// Miejsce w `ALTERNATES`.
    kind: usize,
    name: Rc<str>,
}

/// Wartość `font-variant-alternates`: nazwane odmiany i to, czy włączyć dawne formy liter.
pub fn alternates(c: &mut Cur) -> Option<(Vec<Alternate>, bool)> {
    let (mut out, mut old) = (Vec::new(), false);
    if c.keyword("normal") {
        return Some((out, old));
    }
    while !c.done() {
        if !old && c.keyword("historical-forms") {
            old = true;
            continue;
        }
        let (function, mut args) = c.function()?;
        let kind = ALTERNATES.iter().position(|a| a.0.eq_ignore_ascii_case(&function)).filter(|&k| out.iter().all(|a: &Alternate| a.kind != k))?;
        loop {
            out.push(Alternate { kind, name: args.ident()?.into() });
            if !args.comma() {
                break;
            }
        }
        args.done().then_some(())?;
    }
    (old || !out.is_empty()).then_some((out, old))
}

/// Jedna nazwa z reguły `@font-feature-values` i cechy, które włącza.
pub struct Named {
    family: Rc<str>,
    alternate: Alternate,
    features: Vec<Feature>,
}

/// Rozkłada `@font-feature-values Rodzina { @styleset { nazwa: 2 } }`.
pub fn feature_values(families: &str, body: &str) -> Vec<Named> {
    let mut out = Vec::new();
    for block in body.split('}') {
        let Some((kind, decls)) = block.split_once('{') else { continue };
        let kind = kind.trim().trim_start_matches('@');
        let Some(kind) = ALTERNATES.iter().position(|a| a.0.eq_ignore_ascii_case(kind)) else { continue };
        for d in sheet::declarations(decls, 0) {
            let numbers: Option<Vec<u16>> = d.value.of(decls).split_ascii_whitespace().map(|n| n.parse().ok()).collect();
            let Some(numbers) = numbers.filter(|n| !n.is_empty()) else { continue };
            let (function, base, indexed) = ALTERNATES[kind];
            let at = |n: u16| tag(base) + ((n as u32 / 10) << 8) + n as u32 % 10;
            let features = match (function, &numbers[..]) {
                _ if indexed && numbers[0] > 99 => continue,
                ("character-variant", [n, rest @ ..]) => vec![(at(*n), rest.first().copied().unwrap_or(1))],
                ("styleset", all) => all.iter().filter(|n| **n < 100).map(|n| (at(*n), 1)).collect(),
                (_, [n, ..]) => vec![(tag(base), *n)],
                _ => continue,
            };
            let families = families.split(',').map(|f| f.trim().trim_matches(['"', '\'']).to_ascii_lowercase());
            out.extend(families.map(|f| Named { family: f.into(), alternate: Alternate { kind, name: d.name.of(decls).into() }, features: features.clone() }));
        }
    }
    out
}

/// Cechy nazwanych odmian. Nazwy bierzemy z pierwszej rodziny z listy, która ma swoją regułę.
pub(crate) fn named(wanted: &[Alternate], families: &[Box<str>], known: &[Named]) -> Vec<Feature> {
    let of = |f: &Box<str>| known.iter().filter(|k| k.family.eq_ignore_ascii_case(f)).collect::<Vec<_>>();
    let own = families.iter().map(of).find(|k| !k.is_empty()).unwrap_or_default();
    wanted.iter().filter_map(|w| own.iter().rev().find(|k| k.alternate == *w)).flat_map(|k| k.features.iter().copied()).collect()
}

/// `font-palette`.
#[derive(Clone, PartialEq, Debug)]
pub enum FontPalette {
    Normal,
    Light,
    Dark,
    Named(Rc<str>),
}

/// Colours for one font family, or for all without a name: the number of the palette in the font
/// (-1 is the first one for light backgrounds and -2 for dark ones) and the entries replaced in it.
pub type Palette = (Option<Rc<str>>, i32, Vec<(u16, [u8; 4])>);

/// A name from `@font-palette-values` and what it means for each listed family.
pub type NamedPalette = (Box<str>, Vec<Palette>);

pub(crate) fn palette(c: &mut Cur) -> Option<FontPalette> {
    let word = c.ident()?;
    Some(match &*word.to_ascii_lowercase() {
        "normal" => FontPalette::Normal,
        "light" => FontPalette::Light,
        "dark" => FontPalette::Dark,
        _ if word.starts_with("--") => FontPalette::Named(word.into()),
        _ => return None,
    })
}

pub fn palette_values(name: &str, body: &str) -> Option<NamedPalette> {
    name.starts_with("--").then_some(())?;
    let (mut families, mut base, mut colors) = (Vec::new(), 0, Vec::new());
    for d in sheet::declarations(body, 0) {
        let mut c = Cur::new(d.value.of(body), sheet::UNITS);
        let _: Option<()> = (|| {
            match &*d.name.of(body).to_ascii_lowercase() {
                "font-family" => families = c.split_commas().into_iter().map(|mut c| family(&mut c)).collect::<Option<Vec<Rc<str>>>>()?,
                "base-palette" => base = c.one_of(&[("light", -1), ("dark", -2)]).or_else(|| c.integer().filter(|n| *n >= 0)).filter(|_| c.done())?,
                "override-colors" => {
                    let one = |mut c: Cur| {
                        // A number past the end of the palette is allowed and changes nothing.
                        let i = c.integer().filter(|i| *i >= 0).map(|i| u16::try_from(i).unwrap_or(u16::MAX))?;
                        let Paint::Color(v) = color::parse(&mut c).filter(|_| c.done())? else { return None };
                        Some((i, [v.r, v.g, v.b, v.a]))
                    };
                    colors = c.split_commas().into_iter().map(one).collect::<Option<_>>()?
                }
                _ => {}
            }
            Some(())
        })();
    }
    (!families.is_empty()).then(|| (name.into(), families.into_iter().map(|f| (Some(f), base, colors.clone())).collect()))
}

/// Name of a font family: quoted or several words.
pub fn family<T: From<String>>(c: &mut Cur) -> Option<T> {
    if let Some(s) = c.string() {
        return Some(s.to_string().into());
    }
    let words: Vec<_> = std::iter::from_fn(|| c.ident()).collect();
    (!words.is_empty() && c.done()).then(|| words.join(" ").into())
}

/// The words of one property from `VARIANTS` that turn on these features.
pub(crate) fn words(property: &str, features: &[Feature]) -> String {
    let all = VARIANTS.iter().find(|v| v.0 == property).map_or(&[][..], |v| v.1);
    let on = |k: &&Keyword| k.2.iter().all(|f| features.contains(&(tag(f.0), f.1)));
    let words: Vec<&Keyword> = all.iter().filter(on).collect();
    // `all-small-caps` also has the features of `small-caps`.
    let hidden = |k: &Keyword| words.iter().any(|o| o.1 == k.1 && o.2.len() > k.2.len());
    let words: Vec<&str> = words.iter().filter(|k| !hidden(k)).map(|k| k.0).collect();
    if words.is_empty() { "normal".into() } else { words.join(" ") }
}

pub(crate) fn tag_name(t: Tag) -> String {
    t.to_be_bytes().iter().map(|&b| b as char).collect()
}

fn no_ligatures() -> Vec<Feature> {
    [b"liga", b"clig", b"dlig", b"hlig", b"calt"].map(|t| (tag(t), 0)).into()
}

/// Lista par „nazwa w cudzysłowie i wartość”. Powtórzona nazwa zastępuje wcześniejszą.
fn settings<T>(c: &mut Cur, value: impl Fn(&mut Cur) -> Option<T>) -> Option<Vec<(Tag, T)>> {
    let mut out: Vec<(Tag, T)> = Vec::new();
    if c.keyword("normal") {
        return Some(out);
    }
    loop {
        let name = c.string()?;
        let t = tag(name.as_bytes().try_into().ok().filter(|n: &&[u8; 4]| n.iter().all(|b| (0x20..0x7F).contains(b)))?);
        let v = value(c)?;
        out.retain(|s| s.0 != t);
        out.push((t, v));
        if !c.comma() {
            return Some(out);
        }
    }
}

pub fn feature_settings(c: &mut Cur) -> Option<Vec<Feature>> {
    // Sama nazwa włącza cechę.
    let number = |c: &mut Cur| c.number().filter(|n| *n >= 0.0 && n.fract() == 0.0).map(|n| n as u16);
    settings(c, |c| c.one_of(&[("on", 1), ("off", 0)]).or_else(|| c.attempt(number)).or(Some(1)))
}

pub fn variation_settings(c: &mut Cur) -> Option<Vec<(Tag, f32)>> {
    settings(c, |c| c.number())
}

/// Dimensions of a font that `font-size-adjust` can hold constant.
pub(crate) const DIMENSIONS: [&str; 5] = ["ex-height", "cap-height", "ch-width", "ic-width", "ic-height"];

/// `font-size-adjust`: a place in `DIMENSIONS` and its size relative to the font size. No size means `from-font`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Adjust(pub u8, pub Option<f32>);

pub(crate) fn adjust(c: &mut Cur) -> Option<Option<Adjust>> {
    if c.keyword("none") {
        return Some(None);
    }
    let dimension = c.try_ident(|s| DIMENSIONS.iter().position(|d| d.eq_ignore_ascii_case(s))).unwrap_or(0);
    let size = if c.keyword("from-font") { None } else { Some(c.number().filter(|n| *n >= 0.0)?) };
    Some(Some(Adjust(dimension as u8, size)))
}

/// Szerokość kroju w procentach.
pub fn stretch(c: &mut Cur) -> Option<f32> {
    let word = c.one_of(&[
        ("ultra-condensed", 50.0), ("extra-condensed", 62.5), ("condensed", 75.0), ("semi-condensed", 87.5), ("normal", 100.0),
        ("semi-expanded", 112.5), ("expanded", 125.0), ("extra-expanded", 150.0), ("ultra-expanded", 200.0),
    ]);
    word.or_else(|| c.percent().filter(|p| *p >= 0.0).map(|p| p * 100.0))
}

/// Cechy wynikające ze stylu od najsłabszej. Przy powtórzeniach wygrywa ostatnia.
/// Kapitaliki są osobno, bo trzeba je dorobić, gdy font ich nie ma.
pub(crate) fn features(r: &Rare, letter_spacing: bool, named: Vec<Feature>) -> Vec<Feature> {
    let mut out: Vec<Feature> = Vec::new();
    if !r.kerning {
        out.push((tag(b"kern"), 0));
    }
    if r.optimize_speed {
        out.extend(no_ligatures());
    }
    for list in [&r.variant_ligatures, &r.variant_numeric, &r.variant_east_asian, &r.variant_position] {
        out.extend(list.iter().flat_map(|l| l.iter()));
    }
    if r.alternates.1 {
        out.push((tag(b"hist"), 1));
    }
    out.extend(named);
    // Rozstrzelone litery nie mogą się łączyć, chyba że autor zażąda tego wprost.
    if letter_spacing {
        out.extend(no_ligatures());
    }
    out.extend(r.feature_settings.iter().flat_map(|l| l.iter()));
    out
}
