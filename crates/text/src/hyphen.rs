//! Automatic hyphenation: Liang's algorithm over patterns from TeX.
//!
//! A dictionary is unpacked when the first word of its language needs dividing and lives until the program ends.

use std::{cell::RefCell, collections::HashMap, io::Read, rc::Rc};

/// Made by `tools/hyphens.py`.
const PACKED: &[(&str, &[u8])] = &[
    ("en", include_bytes!("../hyphens/en.br")),
    ("de", include_bytes!("../hyphens/de.br")),
    ("pl", include_bytes!("../hyphens/pl.br")),
    ("fr", include_bytes!("../hyphens/fr.br")),
    ("es", include_bytes!("../hyphens/es.br")),
    ("it", include_bytes!("../hyphens/it.br")),
    ("pt", include_bytes!("../hyphens/pt.br")),
    ("nl", include_bytes!("../hyphens/nl.br")),
];

struct Dictionary {
    text: String,
    /// Where the patterns start in the text. They are sorted by their letters.
    starts: Vec<u32>,
    /// Fewest letters before and after a hyphen.
    least: (usize, usize),
}

impl Dictionary {
    fn unpack(data: &[u8]) -> Option<Dictionary> {
        let mut text = String::new();
        brotli_decompressor::Decompressor::new(data, 4096).read_to_string(&mut text).ok()?;
        text.push('\n');
        let mut starts: Vec<u32> = std::iter::once(0).chain(text.match_indices('\n').map(|(i, _)| i as u32 + 1)).collect();
        starts.pop();
        let (a, b) = text.lines().next()?.split_once(' ')?;
        let least = (a.parse().ok()?, b.parse().ok()?);
        starts.remove(0);
        Some(Dictionary { least, text, starts })
    }

    fn pattern(&self, i: usize) -> &str {
        let rest = &self.text[self.starts[i] as usize..];
        &rest[..rest.find('\n').unwrap_or(rest.len())]
    }

    /// The letter number `n` of a pattern. Zero stands for its end, so it sorts first.
    fn letter(&self, i: usize, n: usize) -> char {
        self.pattern(i).chars().filter(|c| !c.is_ascii_digit()).nth(n).unwrap_or('\0')
    }

    /// For every letter, whether the word may be divided before it.
    fn divide(&self, word: &[char]) -> Vec<bool> {
        let dotted: Vec<char> = std::iter::once('.').chain(word.iter().copied()).chain(['.']).collect();
        // Numbers in the gaps: an odd one allows a hyphen.
        let mut gaps = vec![0u8; dotted.len() + 1];
        for from in 0..dotted.len() {
            let (mut lo, mut hi) = (0, self.starts.len());
            for (n, &c) in dotted[from..].iter().enumerate() {
                let count = |f: &dyn Fn(char) -> bool| {
                    let (mut a, mut b) = (lo, hi);
                    while a < b {
                        let mid = (a + b) / 2;
                        if f(self.letter(mid, n)) { a = mid + 1 } else { b = mid }
                    }
                    a
                };
                (lo, hi) = (count(&|l| l < c), count(&|l| l <= c));
                if lo >= hi {
                    break;
                }
                if self.letter(lo, n + 1) == '\0' {
                    let mut at = from;
                    for c in self.pattern(lo).chars() {
                        match c.to_digit(10) {
                            Some(d) => gaps[at] = gaps[at].max(d as u8),
                            None => at += 1,
                        }
                    }
                }
            }
        }
        let n = word.len();
        (0..n).map(|i| i >= self.least.0 && n - i >= self.least.1 && gaps[i + 1] % 2 == 1).collect()
    }
}

thread_local! {
    static KNOWN: RefCell<HashMap<&'static str, Option<Rc<Dictionary>>>> = RefCell::default();
}

/// Places, in bytes, where a word may be divided. `limits` are the fewest letters in the word, before the hyphen and after it.
/// Nothing for an unknown language.
pub fn hyphenate(word: &str, lang: &str, limits: [u8; 3]) -> Vec<usize> {
    let main = lang.split(['-', '_']).next().unwrap_or_default();
    let Some(&(lang, data)) = PACKED.iter().find(|p| p.0.eq_ignore_ascii_case(main)) else { return Vec::new() };
    let letters: Vec<(usize, char)> = word.char_indices().collect();
    let [least, before, after] = limits.map(usize::from);
    // Like other browsers, we leave English names alone.
    if letters.len() < least || lang == "en" && letters.first().is_some_and(|c| c.1.is_uppercase()) {
        return Vec::new();
    }
    let known = KNOWN.with_borrow_mut(|k| k.entry(lang).or_insert_with(|| Dictionary::unpack(data).map(Rc::new)).clone());
    let Some(dictionary) = known else { return Vec::new() };
    let lower: Vec<char> = letters.iter().map(|c| if c.1 == '’' { '\'' } else { c.1.to_lowercase().next().unwrap_or(c.1) }).collect();
    let allowed = dictionary.divide(&lower);
    let n = letters.len();
    (before.max(1)..n).filter(|&i| allowed[i] && n - i >= after).map(|i| letters[i].0).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words() {
        let show = |word: &str, lang: &str| {
            let mut out = word.to_string();
            hyphenate(word, lang, [5, 2, 2]).into_iter().rev().for_each(|i| out.insert(i, '-'));
            out
        };
        assert_eq!(show("implementation", "en"), "im-ple-men-ta-tion");
        assert_eq!(show("associate", "en-US"), "as-so-ciate");
        assert_eq!(show("Donaudampfschifffahrt", "De-dE"), "Do-nau-dampf-schiff-fahrt");
        assert_eq!(show("przeglądarka", "pl"), "prze-glą-dar-ka");
        assert_eq!((&*show("London", "en"), &*show("word", "en"), &*show("implementation", "xx")), ("London", "word", "implementation"));
        for lang in PACKED {
            assert!(Dictionary::unpack(lang.1).is_some_and(|d| d.starts.len() > 300), "{}", lang.0);
        }
    }
}
