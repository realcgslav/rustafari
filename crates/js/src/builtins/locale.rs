//! Language tags: reading, the canonical form and likely subtags.
//!
//! The data are in `locales.txt`, made by `tools/locales.mjs`: one table a line, `key=value` sorted by the key.

use std::iter::Peekable;
use std::str::Split;
use std::sync::LazyLock;

static TABLES: LazyLock<Vec<&str>> = LazyLock::new(|| include_str!("locales.txt").lines().collect());
/// Lines of `locales.txt`.
pub enum Table {
    Digits,
    Languages,
    Regions,
    Signs,
    Subdivisions,
    Likely,
}
pub fn entries(t: Table) -> impl Iterator<Item = (&'static str, &'static str)> {
    TABLES.get(t as usize).copied().unwrap_or("").split(' ').filter_map(|e| e.split_once('='))
}
pub fn look(t: Table, key: &str) -> Option<&'static str> {
    let mut s = *TABLES.get(t as usize)?;
    while !s.is_empty() {
        let from = s.as_bytes()[..s.floor_char_boundary(s.len() / 2)].iter().rposition(|c| *c == b' ').map_or(0, |i| i + 1);
        let to = s[from..].find(' ').map_or(s.len(), |i| from + i);
        let (k, v) = s[from..to].split_once('=')?;
        match key.cmp(k) {
            std::cmp::Ordering::Equal => return Some(v),
            std::cmp::Ordering::Less => s = &s[..from.saturating_sub(1)],
            std::cmp::Ordering::Greater => s = s.get(to + 1..).unwrap_or(""),
        }
    }
    None
}

/// Languages known under a name with a variant.
const OLD: [(&str, &str, &str); 7] = [
    ("art", "lojban", "jbo"),
    ("cel", "gaulish", "xtg"),
    ("hy", "arevela", "hy"),
    ("hy", "arevmda", "hyw"),
    ("zh", "guoyu", "zh"),
    ("zh", "hakka", "hak"),
    ("zh", "xiang", "hsn"),
];
/// Other names of values in `-u-`.
const VALUES: [(&str, &str, &str); 11] = [
    ("ca", "ethiopic-amete-alem", "ethioaa"),
    ("ca", "islamicc", "islamic-civil"),
    ("ks", "primary", "level1"),
    ("ks", "tertiary", "level3"),
    ("ms", "imperial", "uksystem"),
    ("tz", "cnckg", "cnsha"),
    ("tz", "eire", "iedub"),
    ("tz", "est", "papty"),
    ("tz", "gmt0", "gmt"),
    ("tz", "uct", "utc"),
    ("tz", "zulu", "utc"),
];

type Parts<'a> = Peekable<Split<'a, char>>;

fn alpha(p: &str, a: usize, b: usize) -> bool {
    (a..=b).contains(&p.len()) && p.bytes().all(|c| c.is_ascii_alphabetic())
}
fn alnum(p: &str, a: usize, b: usize) -> bool {
    (a..=b).contains(&p.len()) && p.bytes().all(|c| c.is_ascii_alphanumeric())
}
pub fn is_language(p: &str) -> bool {
    alpha(p, 2, 3) || alpha(p, 5, 8)
}
pub fn is_script(p: &str) -> bool {
    alpha(p, 4, 4)
}
pub fn is_region(p: &str) -> bool {
    alpha(p, 2, 2) || p.len() == 3 && p.bytes().all(|c| c.is_ascii_digit())
}
fn is_variant(p: &str) -> bool {
    alnum(p, 5, 8) || alnum(p, 4, 4) && p.as_bytes()[0].is_ascii_digit()
}
/// A value of a key in `-u-`, like `gregory` or `islamic-civil`.
pub fn is_type(s: &str) -> bool {
    s.split('-').all(|p| alnum(p, 3, 8))
}
fn sorted_variants(mut v: Vec<String>) -> Option<Vec<String>> {
    v.sort();
    if v.windows(2).any(|w| w[0] == w[1]) { None } else { Some(v) }
}
/// Variants given together, like `fonipa-1996`.
pub fn variants(s: &str) -> Option<Vec<String>> {
    let low = s.to_ascii_lowercase();
    if low.split('-').all(is_variant) { sorted_variants(low.split('-').map(String::from).collect()) } else { None }
}
pub fn title(s: &str) -> String {
    let mut s = s.to_ascii_lowercase();
    if let Some(c) = s.get_mut(..1) {
        c.make_ascii_uppercase();
    }
    s
}

#[derive(Clone, Default, PartialEq)]
pub struct Tag {
    pub lang: String,
    pub script: String,
    pub region: String,
    pub variants: Vec<String>,
    /// Extensions other than `-u-`.
    ext: Vec<String>,
    /// `-u-`: attributes and keys with values.
    attributes: Vec<String>,
    pub keys: Vec<(String, String)>,
}
impl Tag {
    /// The canonical form of a tag, `None` for a malformed one.
    pub fn parse(s: &str) -> Option<Tag> {
        let low = s.to_ascii_lowercase();
        let mut it = low.split('-').peekable();
        let mut t = Tag::language(&mut it)?;
        let mut seen = String::new();
        while let Some(p) = it.next() {
            if !alnum(p, 1, 1) || seen.contains(p) {
                return None;
            }
            seen += p;
            match p {
                "u" => t.read_keys(&mut it)?,
                "t" => t.ext.push(transformed(&mut it)?),
                _ => {
                    let min = if p == "x" { 1 } else { 2 };
                    let from = p.to_string();
                    let e = std::iter::from_fn(|| it.next_if(|q| alnum(q, min, 8))).fold(from, |s, q| s + "-" + q);
                    if e.len() == 1 || p == "x" && it.peek().is_some() {
                        return None;
                    }
                    t.ext.push(e);
                }
            }
        }
        Some(t)
    }
    /// The part before extensions.
    fn language(it: &mut Parts) -> Option<Tag> {
        let mut t = Tag { lang: it.next_if(|p| is_language(p))?.into(), ..Tag::default() };
        t.script = it.next_if(|p| is_script(p)).map(title).unwrap_or_default();
        t.region = it.next_if(|p| is_region(p)).unwrap_or("").to_ascii_uppercase();
        t.variants = sorted_variants(std::iter::from_fn(|| it.next_if(|p| is_variant(p))).map(String::from).collect())?;
        t.replace_old();
        Some(t)
    }
    /// Replaces the names that were given up.
    pub fn replace_old(&mut self) {
        let take = |v: &mut Vec<String>, x: &str| v.iter().position(|y| y == x).map(|i| v.remove(i)).is_some();
        if take(&mut self.variants, "heploc") {
            take(&mut self.variants, "hepburn");
            self.variants.push("alalc97".into());
        }
        if take(&mut self.variants, "polytoni") {
            self.variants.push("polyton".into());
        }
        self.variants.sort();
        self.variants.dedup();
        for (lang, variant, new) in OLD {
            if self.lang == lang && take(&mut self.variants, variant) {
                self.lang = new.into();
            }
        }
        if self.lang == "sgn"
            && let Some(l) = look(Table::Signs, &self.region)
        {
            self.lang = l.into();
            self.region.clear();
        }
        if let Some(new) = look(Table::Languages, &self.lang) {
            let mut p = new.split('-').peekable();
            self.lang = p.next().unwrap_or("").into();
            for (slot, part) in [(&mut self.script, p.next_if(|p| is_script(p))), (&mut self.region, p.next())] {
                if slot.is_empty() {
                    *slot = part.unwrap_or("").into();
                }
            }
        }
        if let Some(new) = look(Table::Regions, &self.region) {
            // A country that fell apart: the part where the language is spoken, or the first.
            let of = std::mem::take(&mut self.region);
            let likely = if new.contains(',') { self.likely().map(|x| x.2) } else { None };
            let first = new.split(',').next().unwrap_or(&of);
            self.region = likely.filter(|r| new.split(',').any(|x| x == *r)).unwrap_or(first).into();
        }
    }
    fn read_keys(&mut self, it: &mut Parts) -> Option<()> {
        while let Some(a) = it.next_if(|p| alnum(p, 3, 8)) {
            self.attributes.push(a.into());
        }
        self.attributes.sort();
        self.attributes.dedup();
        while let Some(k) = it.next_if(|p| alnum(p, 2, 2) && p.as_bytes()[1].is_ascii_alphabetic()) {
            let v: Vec<&str> = std::iter::from_fn(|| it.next_if(|p| alnum(p, 3, 8))).collect();
            if self.key(k).is_none() {
                self.set_key(k, &v.join("-"));
            }
        }
        if self.attributes.is_empty() && self.keys.is_empty() { None } else { Some(()) }
    }
    pub fn key(&self, k: &str) -> Option<&str> {
        self.keys.iter().find(|x| x.0 == k).map(|x| x.1.as_str())
    }
    pub fn set_key(&mut self, k: &str, v: &str) {
        let v = v.to_ascii_lowercase();
        let v = match (k, v.as_str()) {
            (_, "true") | ("kb" | "kc" | "kh" | "kk" | "kn", "yes") => "",
            ("rg" | "sd", v) => look(Table::Subdivisions, v).unwrap_or(v),
            (_, v) => VALUES.iter().find(|x| x.0 == k && x.1 == v).map_or(v, |x| x.2),
        };
        self.keys.retain(|x| x.0 != k);
        self.keys.push((k.into(), v.into()));
        self.keys.sort();
    }
    /// The tag without extensions.
    pub fn base(&self) -> String {
        [&self.script, &self.region]
            .into_iter()
            .chain(&self.variants)
            .filter(|p| !p.is_empty())
            .fold(self.lang.clone(), |s, p| s + "-" + p)
    }
    pub fn full(&self) -> String {
        let mut ext = self.ext.clone();
        if !self.attributes.is_empty() || !self.keys.is_empty() {
            let keys = self.keys.iter().flat_map(|(k, v)| [k, v]).filter(|x| !x.is_empty());
            ext.push(self.attributes.iter().chain(keys).fold("u".to_string(), |s, p| s + "-" + p));
        }
        ext.sort_by_key(|e| (e.starts_with("x-"), e.as_bytes()[0]));
        ext.into_iter().fold(self.base(), |s, e| s + "-" + &e)
    }
    /// Drops everything but the language, script, region and the given keys.
    pub fn keep_only(&mut self, keys: &[&str]) {
        self.variants.clear();
        self.ext.clear();
        self.attributes.clear();
        self.keys.retain(|k| keys.contains(&k.0.as_str()));
    }

    /// The most probable language, script and region.
    fn likely(&self) -> Option<(&str, &str, &str)> {
        let (l, s, r) = (self.lang.as_str(), self.script.as_str(), self.region.as_str());
        let of = [(l, s, r), (l, s, ""), (l, "", r), (l, "", ""), ("und", s, "")];
        // The script tells something about an unknown language, but its absence does not.
        let of = &of[..if s.is_empty() { 4 } else { 5 }];
        let found = of.iter().find_map(|&(l, s, r)| {
            let k = [s, r].into_iter().filter(|p| !p.is_empty()).fold(l.to_string(), |k, p| k + "-" + p);
            look(Table::Likely, &k)
        })?;
        let mut p = found.split('-');
        let mut pick = |own: &'_ str| p.next().filter(|_| own.is_empty());
        Some((
            pick(if l == "und" { "" } else { l }).unwrap_or(l),
            pick(s).unwrap_or(s),
            pick(r).unwrap_or(r),
        ))
    }
    pub fn maximize(&mut self) {
        if let Some((l, s, r)) = self.likely().map(|(l, s, r)| (l.to_string(), s.to_string(), r.to_string())) {
            (self.lang, self.script, self.region) = (l, s, r);
        }
    }
    pub fn minimize(&mut self) {
        self.maximize();
        let (script, region) = (std::mem::take(&mut self.script), std::mem::take(&mut self.region));
        for (s, r) in [("", ""), ("", region.as_str()), (script.as_str(), "")] {
            let t = Tag { lang: self.lang.clone(), script: s.into(), region: r.into(), ..Tag::default() };
            if t.likely() == Some((&self.lang, &script, &region)) {
                (self.script, self.region) = (t.script, t.region);
                return;
            }
        }
        (self.script, self.region) = (script, region);
    }
}
/// The rest of `-t-`: a language perhaps, and fields.
fn transformed(it: &mut Parts) -> Option<String> {
    let is_key = |p: &str| alnum(p, 2, 2) && p.as_bytes()[0].is_ascii_alphabetic() && p.as_bytes()[1].is_ascii_digit();
    let mut out = "t".to_string();
    if it.peek().is_some_and(|p| is_language(p)) {
        out = out + "-" + &Tag::language(it)?.base().to_ascii_lowercase();
    }
    let mut fields: Vec<(&str, String)> = Vec::new();
    while let Some(k) = it.next_if(|p| is_key(p)) {
        let v: Vec<&str> = std::iter::from_fn(|| it.next_if(|p| alnum(p, 3, 8))).collect();
        let v = v.join("-");
        if v.is_empty() {
            return None;
        }
        if fields.iter().all(|f| f.0 != k) {
            fields.push((k, if (k, v.as_str()) == ("m0", "names") { "prprname".into() } else { v }));
        }
    }
    fields.sort();
    for (k, v) in fields {
        out = out + "-" + k + "-" + &v;
    }
    if out.len() == 1 { None } else { Some(out) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical() {
        let of = |s: &str| Tag::parse(s).map(|t| t.full());
        for (a, b) in [
            ("EN-us", "en-US"),
            ("sh", "sr-Latn"),
            ("cnr-BA", "sr-BA"),
            ("hy-SU", "hy-AM"),
            ("sgn-GR", "gss"),
            ("ja-latn-hepburn-heploc", "ja-Latn-alalc97"),
            ("en-u-attr-kn-true-ca-islamicc", "en-u-attr-ca-islamic-civil-kn"),
            ("en-a-bar-u-baz-x-u-foo", "en-a-bar-u-baz-x-u-foo"),
            ("de-t-m0-din-k0-qwertz", "de-t-k0-qwertz-m0-din"),
        ] {
            assert_eq!(of(a).as_deref(), Some(b), "{a}");
        }
        for s in ["", "e", "en-", "root", "en-u", "en-t", "en-t-d0", "en-x", "en-u-c1-abc", "de-fonipa-fonipa"] {
            assert_eq!(of(s), None, "{s}");
        }
    }
    #[test]
    fn likely() {
        let both = |s: &str| {
            let (mut a, mut b) = (Tag::parse(s).unwrap(), Tag::parse(s).unwrap());
            a.maximize();
            b.minimize();
            (a.full(), b.full())
        };
        for (s, max, min) in [
            ("en", "en-Latn-US", "en"),
            ("und", "en-Latn-US", "en"),
            ("zh-Hant", "zh-Hant-TW", "zh-TW"),
            ("pl-Latn-PL", "pl-Latn-PL", "pl"),
            ("xx", "xx", "xx"),
        ] {
            assert_eq!(both(s), (max.to_string(), min.to_string()), "{s}");
        }
    }
}
