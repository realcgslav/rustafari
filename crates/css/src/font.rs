//! Cechy OpenType i osie fontów zmiennych: `font-variant-*`, `font-feature-settings`, `font-variation-settings`.

use crate::{style::Rare, values::Cur};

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
pub(crate) fn features(r: &Rare, letter_spacing: bool) -> Vec<Feature> {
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
    // Rozstrzelone litery nie mogą się łączyć, chyba że autor zażąda tego wprost.
    if letter_spacing {
        out.extend(no_ligatures());
    }
    out.extend(r.feature_settings.iter().flat_map(|l| l.iter()));
    out
}
