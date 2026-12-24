//! Words of languages written without spaces: Thai, Lao, Khmer and Burmese.
//!
//! Other browsers take the longest word they find and look a few words ahead. We choose the best division of the whole
//! stretch: the one that leaves the fewest letters outside the dictionary, then the one with the fewest words.
//! A dictionary is unpacked when the first text of its language shows up and lives until the program ends.

use std::{cell::RefCell, io::Read, rc::Rc};
use swash::text::{ClusterBreak, Codepoint};

/// The first character of the block and the words. Made by `tools/words.py`.
const PACKED: [(u32, &[u8]); 4] = [
    (0xE00, include_bytes!("../words/thai.br")),
    (0xE80, include_bytes!("../words/lao.br")),
    (0x1780, include_bytes!("../words/khmer.br")),
    (0x1000, include_bytes!("../words/burmese.br")),
];

/// Sorted words, each ended with zero, and places where they start.
struct Dictionary {
    letters: Vec<u8>,
    starts: Vec<u32>,
}

impl Dictionary {
    fn unpack(data: &[u8]) -> Option<Dictionary> {
        let mut raw = Vec::new();
        brotli_decompressor::Decompressor::new(data, 4096).read_to_end(&mut raw).ok()?;
        let (mut letters, mut starts) = (Vec::with_capacity(raw.len() * 2), Vec::new());
        for &b in &raw {
            if b < 32 {
                let last = starts.last().map_or(0, |&s| s as usize);
                if !letters.is_empty() {
                    letters.push(0);
                }
                starts.push(letters.len() as u32);
                letters.extend_from_within(last..last + b as usize);
            } else {
                letters.push(b);
            }
        }
        letters.push(0);
        letters.shrink_to_fit();
        Some(Dictionary { letters, starts })
    }

    /// Lengths of the words which start the text, from the shortest.
    fn prefixes(&self, text: &[u8], mut found: impl FnMut(usize)) {
        let mut range = &self.starts[..];
        for (n, &c) in text.iter().enumerate() {
            let at = |&s: &u32| self.letters[s as usize + n];
            range = &range[range.partition_point(|s| at(s) < c)..];
            range = &range[..range.partition_point(|s| at(s) == c)];
            let Some(&first) = range.first() else { return };
            if self.letters[first as usize + n + 1] == 0 {
                found(n + 1);
                range = &range[1..];
            }
        }
    }
}

thread_local! {
    static KNOWN: RefCell<[Option<Rc<Dictionary>>; 4]> = RefCell::default();
}

/// Whether a word can't be divided before `c`: marks, vowels written after their consonant, signs of repetition.
fn follows(c: char) -> bool {
    matches!(c.cluster_break(), ClusterBreak::EX | ClusterBreak::SM | ClusterBreak::ZWJ)
        || matches!(c, '\u{E2F}'..='\u{E3A}' | '\u{E45}'..='\u{E4E}' | '\u{EAF}'..='\u{EBD}' | '\u{EC6}'..='\u{ECE}' | '\u{17B4}'..='\u{17D7}' | '\u{102B}'..='\u{103E}' | '\u{104A}' | '\u{104B}')
}

/// Whether a word can't be divided after `c`: vowels written before their consonant and signs that stack letters.
fn leads(c: char) -> bool {
    matches!(c, '\u{E40}'..='\u{E44}' | '\u{EC0}'..='\u{EC4}' | '\u{17D2}' | '\u{1039}')
}

/// Places, in bytes, where words of the text begin, without its beginning. All of the text belongs to one of the scripts.
pub fn words(text: &str) -> Vec<usize> {
    let Some(at) = text.chars().next().and_then(|c| PACKED.iter().position(|p| (p.0..p.0 + 0x80).contains(&(c as u32)))) else { return Vec::new() };
    let known = KNOWN.with_borrow_mut(|k| {
        if k[at].is_none() {
            k[at] = Dictionary::unpack(PACKED[at].1).map(Rc::new);
        }
        k[at].clone()
    });
    let Some(dictionary) = known else { return Vec::new() };
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let letters: Vec<u8> = chars.iter().map(|c| (c.1 as u32).checked_sub(PACKED[at].0).filter(|&d| d < 0x80).map_or(1, |d| d as u8 + 32)).collect();
    let n = chars.len();
    let border = |i: usize| i == n || !follows(chars[i].1) && (i == 0 || !leads(chars[i - 1].1));
    // For every place, counted from the end: the cost of the rest, where the next part ends and whether it is a word.
    const UNKNOWN: u32 = 100;
    let mut best = vec![(0u32, n, true); n + 1];
    for i in (0..n).rev().filter(|&i| border(i)) {
        let next = (i + 1..=n).find(|&k| border(k)).unwrap_or(n);
        // Letters outside the dictionary make one part.
        best[i] = (best[next].0 + UNKNOWN + best[next].2 as u32, next, false);
        dictionary.prefixes(&letters[i..], |len| {
            let cost = best[(i + len).min(n)].0 + 1;
            if border(i + len) && cost <= best[i].0 {
                best[i] = (cost, i + len, true);
            }
        });
    }
    let mut out = Vec::new();
    let mut i = 0;
    while best[i].1 < n {
        let (_, next, word) = best[i];
        if word || best[next].2 {
            out.push(chars[next].0);
        }
        i = next;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn divided() {
        let show = |text: &str| {
            let mut out = text.to_string();
            words(text).into_iter().rev().for_each(|i| out.insert(i, '|'));
            out
        };
        assert_eq!(show("ภาษาไทยเป็นภาษาที่สวยงาม"), "ภาษา|ไทย|เป็น|ภาษา|ที่|สวยงาม");
        assert_eq!(show("ພາສາລາວ"), "ພາສາລາວ");
        assert_eq!(show("ខ្ញុំស្រលាញ់ភាសាខ្មែរ"), "ខ្ញុំ|ស្រលាញ់|ភាសា|ខ្មែរ");
        assert_eq!(show("မြန်မာစာမြန်မာစာ"), "မြန်မာစာ|မြန်မာစာ");
        for p in PACKED {
            assert!(Dictionary::unpack(p.1).is_some_and(|d| d.starts.len() > 20_000));
        }
    }
}
