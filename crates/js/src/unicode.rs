//! Dane Unicode 17: zbiory znaków, zwijanie wielkości liter i normalizacja.
//!
//! Plik `unicode.bin` buduje `tools/unicode.py`. Rozpakowujemy z niego tylko to,
//! o co ktoś zapyta, więc strony bez takich znaków nic nie płacą.

use crate::string::View;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

static DATA: &[u8] = include_bytes!("unicode.bin");

struct Reader(&'static [u8]);
impl Reader {
    fn num(&mut self) -> Option<u32> {
        let (mut r, mut sh) = (0, 0);
        loop {
            let (&b, rest) = self.0.split_first()?;
            self.0 = rest;
            r |= ((b & 127) as u32) << sh;
            if b < 128 {
                return Some(r);
            }
            sh += 7;
        }
    }
    fn bytes(&mut self) -> Option<&'static [u8]> {
        let n = self.num()? as usize;
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }
}

fn entries() -> impl Iterator<Item = (&'static str, &'static [u8])> {
    let mut r = Reader(DATA);
    r.num();
    std::iter::from_fn(move || Some((std::str::from_utf8(r.bytes()?).ok()?, r.bytes()?)))
}
fn entry(name: &str) -> Reader {
    Reader(entries().find(|e| e.0 == name).map_or(&[], |e| e.1))
}

/// Rozłączne przedziały w kolejności rosnącej, oba końce należą do zbioru.
pub type Ranges = Vec<(u32, u32)>;

pub fn contains(r: &[(u32, u32)], c: u32) -> bool {
    r.binary_search_by(|&(a, b)| {
        if b < c {
            std::cmp::Ordering::Less
        } else if a > c {
            std::cmp::Ordering::Greater
        } else {
            std::cmp::Ordering::Equal
        }
    })
    .is_ok()
}

/// Zbiór `\p{prop}` lub `\p{prop=value}`.
pub fn property(prop: &str, value: Option<&str>) -> Option<&'static Ranges> {
    static CACHE: Mutex<Option<HashMap<&'static str, &'static Ranges>>> = Mutex::new(None);
    let (prefix, name) = match (prop, value) {
        ("General_Category" | "gc", Some(v)) => ("gc=", v),
        ("Script" | "sc", Some(v)) => ("sc=", v),
        ("Script_Extensions" | "scx", Some(v)) => ("scx=", v),
        (_, Some(_)) => return None,
        (p, None) => ("", p),
    };
    let find = |prefix: &str| {
        entries().find(|(k, _)| {
            k.strip_prefix(prefix).is_some_and(|k| !(prefix.is_empty() && is_internal(k)) && k.split('|').any(|n| n == name))
        })
    };
    let (key, data) = find(prefix)
        // Skrypty bez rozszerzeń mają jeden wspólny wpis.
        .or_else(|| (prefix == "scx=").then(|| find("sc=")).flatten())
        .or_else(|| (prefix.is_empty()).then(|| find("gc=")).flatten())?;
    // Najwyżej kilkaset zbiorów o stałym rozmiarze, więc trzymamy je na zawsze.
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    Some(cache.get_or_insert_default().entry(key).or_insert_with(|| {
        let mut r = Reader(data);
        let (mut out, mut at) = (Vec::new(), 0);
        while let (Some(gap), Some(len)) = (r.num(), r.num()) {
            out.push((at + gap, at + gap + len));
            at += gap + len + 1;
        }
        Box::leak(Box::new(out))
    }))
}
fn is_internal(k: &str) -> bool {
    k.contains('=') || matches!(k, "fold" | "decomp" | "ccc")
}

/// Ciągi znaków właściwości z flagą `v`, np. `RGI_Emoji`.
pub fn string_property(name: &str) -> Option<Vec<Vec<u32>>> {
    let known = |k: &str| k.strip_prefix("str=").is_some_and(|k| name == "RGI_Emoji" || k == name);
    let mut out = Vec::new();
    for (_, data) in entries().filter(|e| known(e.0)) {
        let mut r = Reader(data);
        while let Some(n) = r.num() {
            out.push((0..n).filter_map(|_| r.num()).collect());
        }
    }
    (!out.is_empty()).then_some(out)
}

pub fn is_id_start(c: u32) -> bool {
    if c < 128 {
        return (c as u8 as char).is_ascii_alphabetic() || c == b'$' as u32 || c == b'_' as u32;
    }
    static S: OnceLock<Option<&'static Ranges>> = OnceLock::new();
    S.get_or_init(|| property("ID_Start", None)).is_some_and(|r| contains(r, c))
}
pub fn is_id_continue(c: u32) -> bool {
    if c < 128 {
        return (c as u8 as char).is_ascii_alphanumeric() || c == b'$' as u32 || c == b'_' as u32;
    }
    static S: OnceLock<Option<&'static Ranges>> = OnceLock::new();
    c == 0x200C || c == 0x200D || S.get_or_init(|| property("ID_Continue", None)).is_some_and(|r| contains(r, c))
}

type Folds = Vec<(u32, u32)>;
pub fn folds() -> &'static Folds {
    static F: OnceLock<Folds> = OnceLock::new();
    F.get_or_init(|| {
        let mut r = entry("fold");
        let (mut out, mut c) = (Vec::new(), 0);
        while let (Some(gap), Some(z)) = (r.num(), r.num()) {
            c += gap;
            let d = if z & 1 == 1 { -(z.div_ceil(2) as i32) } else { (z / 2) as i32 };
            out.push((c, c.wrapping_add_signed(d)));
        }
        out
    })
}
/// Proste zwijanie wielkości liter.
pub fn fold(c: u32) -> u32 {
    if c < 128 {
        return if (65..91).contains(&c) { c + 32 } else { c };
    }
    let f = folds();
    f.binary_search_by_key(&c, |e| e.0).map_or(c, |i| f[i].1)
}

struct Norm {
    /// Znak -> (zgodnościowy, rozkład).
    decomp: HashMap<u32, (bool, Vec<u32>)>,
    comp: HashMap<(u32, u32), u32>,
    ccc: HashMap<u32, u8>,
}
fn norm() -> &'static Norm {
    static N: OnceLock<Norm> = OnceLock::new();
    N.get_or_init(|| {
        let mut n = Norm { decomp: HashMap::new(), comp: HashMap::new(), ccc: HashMap::new() };
        let (mut r, mut c) = (entry("decomp"), 0);
        while let (Some(gap), Some(h)) = (r.num(), r.num()) {
            c += gap;
            let seq: Vec<u32> = (0..h / 4).filter_map(|_| r.num()).collect();
            if h & 3 == 0
                && let [a, b] = seq[..]
            {
                n.comp.insert((a, b), c);
            }
            n.decomp.insert(c, (h & 1 == 1, seq));
        }
        let (mut r, mut c) = (entry("ccc"), 0);
        while let (Some(gap), Some(k)) = (r.num(), r.num()) {
            c += gap;
            n.ccc.insert(c, k as u8);
        }
        n
    })
}

const S: u32 = 0xAC00;
fn decompose(n: &Norm, c: u32, compat: bool, out: &mut Vec<u32>) {
    if (S..S + 11172).contains(&c) {
        let i = c - S;
        out.extend([0x1100 + i / 588, 0x1161 + i % 588 / 28]);
        if !i.is_multiple_of(28) {
            out.push(0x11A7 + i % 28);
        }
        return;
    }
    match n.decomp.get(&c) {
        Some((k, seq)) if compat || !k => seq.iter().for_each(|&d| decompose(n, d, compat, out)),
        _ => out.push(c),
    }
}
fn compose_pair(n: &Norm, a: u32, b: u32) -> Option<u32> {
    if (0x1100..0x1113).contains(&a) && (0x1161..0x1176).contains(&b) {
        return Some(S + ((a - 0x1100) * 21 + b - 0x1161) * 28);
    }
    if (S..S + 11172).contains(&a) && (a - S).is_multiple_of(28) && (0x11A8..0x11C3).contains(&b) {
        return Some(a + b - 0x11A7);
    }
    n.comp.get(&(a, b)).copied()
}

/// Canonical combining class: 0 for anything but a mark, 230 for the ones above a letter.
pub fn combining_class(c: u32) -> u8 {
    norm().ccc.get(&c).copied().unwrap_or(0)
}

/// Normalizacja NFC/NFD/NFKC/NFKD.
pub fn normalize(s: View, compose: bool, compat: bool) -> Vec<u16> {
    let n = norm();
    let ccc = |c: u32| n.ccc.get(&c).copied().unwrap_or(0);
    let mut d = Vec::with_capacity(s.len());
    for c in s.code_points() {
        decompose(n, c, compat, &mut d);
    }
    let mut i = 0;
    while i < d.len() {
        let end = d[i..].iter().position(|&c| ccc(c) == 0).map_or(d.len(), |k| i + k);
        d[i..end].sort_by_key(|&c| ccc(c));
        i = end + 1;
    }
    if compose {
        let mut out: Vec<u32> = Vec::with_capacity(d.len());
        let mut starter: Option<usize> = None;
        let mut last = 0;
        for c in d {
            let k = ccc(c);
            if let Some(s) = starter
                && (s + 1 == out.len() || last < k)
                && let Some(x) = compose_pair(n, out[s], c)
            {
                out[s] = x;
                continue;
            }
            if k == 0 {
                starter = Some(out.len());
            }
            last = k;
            out.push(c);
        }
        d = out;
    }
    let mut u = Vec::with_capacity(d.len());
    d.into_iter().for_each(|c| crate::string::push_code_point(&mut u, c));
    u
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::string::JsStr;
    #[test]
    fn dane() {
        assert!(is_id_start('ż' as u32) && !is_id_start('€' as u32));
        assert!(contains(property("Script", Some("Greek")).unwrap(), 'λ' as u32));
        assert!(property("Lu", None).is_some() && property("scx", Some("Latn")).is_some());
        assert!(property("fold", None).is_none());
        assert_eq!(fold('Ż' as u32), 'ż' as u32);
        assert!(string_property("RGI_Emoji").unwrap().len() > 3000);
        let s = JsStr::from("zażółć");
        let d = normalize(s.view(), false, false);
        assert_eq!(d.len(), 9);
        assert!(JsStr::wide(&normalize(View::W(&d), true, false)) == s);
    }
}
