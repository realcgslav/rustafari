//! Text in the order a person writes it. A file only says which shape stands where: Arabic often runs backwards in it, with a separate
//! character for every shape of a letter, and an Indian vowel stands before the consonant it is written after.

use crate::wire::Line;
use swash::text::{BidiClass as C, Codepoint};

/// A letter, or all shapes that stand for one text, and the part of the row they take.
#[derive(Clone, Debug, Default)]
pub struct Cell {
    pub text: String,
    pub from: f64,
    pub to: f64,
}

impl Cell {
    pub fn blank(&self) -> bool {
        self.text.chars().all(char::is_whitespace)
    }

    /// Only signs over or under another letter.
    fn mark(&self) -> bool {
        self.text.chars().all(|c| c.combining_class() != 0)
    }

    fn middle(&self) -> f64 {
        (self.from + self.to) / 2.0
    }
}

/// Whether the text has letters written from the right.
pub fn leftward(text: &str) -> bool {
    text.chars().any(|c| c >= '\u{590}' && matches!(c.bidi_class(), C::R | C::AL))
}

/// The letters behind a shape: joined ones, positions of Arabic letters, forms for vertical lines, and radicals that look like a sign.
pub fn plain(c: char) -> String {
    match c {
        // Brackets and commas for vertical lines are the wide ones. U+FE30 is a colon in old Chinese fonts.
        '\u{FE10}'..='\u{FE19}' | '\u{FE31}'..='\u{FE48}' => c.decompose_compatible().map(|c| if ('!'..='~').contains(&c) { char::from_u32(c as u32 + 0xFEE0).unwrap() } else { c }).collect(),
        // Signs that stand alone have a space for a letter.
        '\u{2F00}'..='\u{2FD5}' | '\u{FB00}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFC}' => c.decompose_compatible().filter(|c| *c != ' ' || c.combining_class() != 0).collect(),
        // What only steers how a text is laid out. The direction comes from the paper.
        '\u{200B}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}' => String::new(),
        _ => c.into(),
    }
}

/// Characters that are one letter: `a` with an accent after it, both halves of an Indian vowel.
fn composed(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match out.chars().last().filter(|_| c >= '\u{300}').and_then(|a| char::compose(a, c)) {
            Some(one) => {
                out.pop();
                out.push(one);
            }
            None => out.push(c),
        }
    }
    out
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Right,
    Left,
    Number,
    /// Belongs to a number that it touches: `7:30`, `10%`.
    Joint,
    Other,
}

fn kind(text: &str) -> Kind {
    let mut out = Kind::Other;
    for c in text.chars() {
        match c.bidi_class() {
            C::R | C::AL => return Kind::Right,
            C::L => return Kind::Left,
            C::EN | C::AN => out = Kind::Number,
            C::ES | C::CS | C::ET if out == Kind::Other => out = Kind::Joint,
            _ => {}
        }
    }
    out
}

/// Which cells run rightward in a row that runs leftward, given from the left: Latin words with what lies between them, and numbers.
fn rightward(kinds: &[Kind], signs: &[char]) -> Vec<bool> {
    let mut out: Vec<bool> = kinds.iter().map(|k| matches!(k, Kind::Left | Kind::Number)).collect();
    let mut i = 0;
    // Whether there was a letter since the last one from the right.
    let mut letter = false;
    while i < kinds.len() {
        letter = match kinds[i] {
            Kind::Left => true,
            Kind::Right => false,
            _ => letter,
        };
        if !out[i] {
            i += 1;
            continue;
        }
        let next = (i + 1..kinds.len()).find(|&j| !matches!(kinds[j], Kind::Other | Kind::Joint)).unwrap_or(kinds.len());
        let between = &kinds[i + 1..next];
        let joined = match kinds.get(next) {
            Some(Kind::Left) => true,
            Some(Kind::Number) => letter || between.len() <= 1 && between.iter().all(|k| *k == Kind::Joint),
            _ => false,
        };
        if joined {
            out[i + 1..next].fill(true);
        } else if kinds[i] == Kind::Number || letter {
            // A sign of percent or of a currency stays at its number.
            let touching = between.iter().take_while(|k| **k == Kind::Joint).count();
            if touching == 1 && kinds[i] == Kind::Number && between.len() > 1 {
                out[i + 1] = true;
            }
        }
        i = next;
    }
    // A bracket that opened in such a part closes in it.
    for i in 1..out.len() {
        let run = || (0..i).rev().take_while(|&j| out[j]).map(|j| signs[j]);
        out[i] |= run().any(|c| closing(c) == Some(signs[i])) && !run().any(|c| c == signs[i]);
    }
    out
}

/// Brings the cells of a row from the order on paper into that of writing: undoes the Unicode bidirectional algorithm.
/// `base` says whether the row as a whole runs leftward. The answer has for each cell whether it does.
pub fn logical(cells: Vec<Cell>, base: bool) -> Vec<(Cell, bool)> {
    let kinds: Vec<Kind> = cells.iter().map(|c| kind(&c.text)).collect();
    let signs: Vec<char> = cells.iter().map(|c| c.text.chars().next().unwrap_or(' ')).collect();
    // Parts that run leftward: all of the row, or from a letter that does to the last one before a Latin letter.
    let mut parts = vec![];
    if base {
        parts.push(0..cells.len());
    } else {
        let mut open: Option<std::ops::Range<usize>> = None;
        for (i, k) in kinds.iter().enumerate() {
            match k {
                Kind::Right => open = Some(open.map_or(i, |o| o.start)..i + 1),
                Kind::Left => parts.extend(open.take()),
                _ => {}
            }
        }
        parts.extend(open);
    }
    let mut order: Vec<(usize, bool)> = (0..cells.len()).map(|i| (i, false)).collect();
    for part in parts {
        let right = rightward(&kinds[part.clone()], &signs[part.clone()]);
        let mut to = part.start;
        for run in right.chunk_by(|a, b| a == b).scan(part.start, |at, r| {
            *at += r.len();
            Some((*at - r.len()..*at, r[0]))
        }).collect::<Vec<_>>().into_iter().rev() {
            let (run, right) = run;
            let mut write = |i: usize| {
                order[to] = (i, !right);
                to += 1;
            };
            if right { run.for_each(&mut write) } else { run.rev().for_each(&mut write) }
        }
    }
    let mut cells: Vec<Option<Cell>> = cells.into_iter().map(Some).collect();
    order.into_iter().map(|(i, left)| (cells[i].take().unwrap(), left)).collect()
}

/// Sorts cells by their places on paper. One that is there twice, to look bold, stays once.
pub fn sorted(mut cells: Vec<Cell>, size: f64) -> Vec<Cell> {
    cells.sort_by(|a, b| a.middle().total_cmp(&b.middle()));
    let mut out: Vec<Cell> = Vec::with_capacity(cells.len());
    for c in cells {
        let twice = |o: &Cell| o.text == c.text && !c.blank() && c.middle() - o.middle() < (0.15 * size).min(0.4 * (c.to - c.from));
        if !out.iter().rev().take(2).any(twice) {
            out.push(c);
        }
    }
    out
}

/// Sorts the cells of a row by their places on paper, with signs behind the letters they stand at, and fills the gaps with spaces.
pub fn on_paper(cells: Vec<Cell>, size: f64) -> Vec<Cell> {
    let (marks, cells): (Vec<Cell>, Vec<Cell>) = cells.into_iter().partition(Cell::mark);
    let mut cells = sorted(cells, size);
    for m in marks {
        let far = |c: &Cell| (c.from - m.middle()).max(m.middle() - c.to).max(0.0) + (c.middle() - m.middle()).abs() * 0.01;
        match cells.iter_mut().filter(|c| !c.blank()).min_by(|a, b| far(a).total_cmp(&far(b))) {
            // The same sign twice is one that was drawn twice.
            Some(c) if c.text.ends_with(&m.text) => {}
            Some(c) => c.text.push_str(&m.text),
            None => cells.push(m),
        }
    }
    let mut out: Vec<Cell> = Vec::with_capacity(cells.len());
    for mut c in cells {
        // Signs in the order that Unicode gives them.
        let mut letters: Vec<char> = c.text.chars().collect();
        letters.chunk_by_mut(|_, b| b.combining_class() != 0).for_each(|l| l[1..].sort_by_key(|c| c.combining_class()));
        c.text = letters.into_iter().collect();
        if let Some(l) = out.last() {
            let end = l.to;
            if c.from - end > 0.12 * size && !l.blank() && !c.blank() {
                out.push(Cell { text: " ".into(), from: end, to: c.from });
            }
        }
        out.push(c);
    }
    out
}

/// Turns the brackets of leftward text around, if they fit together better that way. Some programs write the character that was
/// typed and some the one that looks like the shape on paper, so all brackets of a page decide together.
pub fn brackets(rows: &mut [Vec<(Cell, bool)>]) {
    let sign = |c: &(Cell, bool)| {
        let mut chars = c.0.text.chars();
        chars.next().filter(|_| c.1 && chars.next().is_none())
    };
    let pairs = |turned: bool| {
        let mut n = 0;
        for row in rows.iter() {
            let mut open = vec![];
            for c in row.iter().filter_map(sign).filter_map(|c| if turned { c.mirror() } else { Some(c) }) {
                if let Some(end) = closing(c) {
                    open.push(end);
                } else if open.last() == Some(&c) {
                    open.pop();
                    n += 1;
                }
            }
        }
        n
    };
    if pairs(true) > pairs(false) {
        for c in rows.iter_mut().flatten() {
            if let Some(m) = sign(c).and_then(|c| c.mirror()) {
                c.0.text = m.into();
            }
        }
    }
}

fn closing(c: char) -> Option<char> {
    c.closing_bracket().or(match c {
        '«' => Some('»'),
        '‹' => Some('›'),
        _ => None,
    })
}

/// The place of a character in the block of its Indian script. All of them have the same plan.
fn indian(c: char) -> Option<(u32, u32)> {
    ('\u{900}'..='\u{DFF}').contains(&c).then_some((c as u32 & !0x7F, c as u32 & 0x7F))
}

fn consonant(c: char) -> bool {
    indian(c).is_some_and(|(block, at)| if block == 0xD80 { (0x1A..=0x46).contains(&at) } else { matches!(at, 0x15..=0x39 | 0x58..=0x5F) })
}

/// Vowels that stand before the consonant they are spoken after.
fn early(c: char) -> bool {
    matches!(c, '\u{93F}' | '\u{9BF}' | '\u{9C7}' | '\u{9C8}' | '\u{A3F}' | '\u{ABF}' | '\u{B47}' | '\u{BC6}'..='\u{BC8}' | '\u{D46}'..='\u{D48}' | '\u{DD9}'..='\u{DDB}')
}

/// Joins a consonant to the next one.
fn joiner(c: char) -> bool {
    c.combining_class() == 9
}

/// Where the group of consonants ends that starts at `i`.
fn group(t: &[char], mut i: usize) -> usize {
    while t.get(i).is_some_and(|c| consonant(*c)) {
        i += 1;
        i += t.get(i).is_some_and(|c| c.combining_class() == 7) as usize;
        if !(t.get(i).is_some_and(|c| joiner(*c)) && t.get(i + 1).is_some_and(|c| consonant(*c))) {
            break;
        }
        i += 1;
    }
    i
}

/// Puts vowels and signs behind their consonants, where the file has them in the order of the shapes.
pub fn syllables(lines: &mut [Line]) {
    let mut words: Vec<&mut String> = lines.iter_mut().flat_map(|l| &mut l.words).map(|w| &mut w.text).filter(|t| t.chars().any(|c| c >= '\u{300}')).collect();
    // One such vowel at the start of a word may be a fault, but not every fifth.
    let (mut all, mut lost) = (0, 0);
    for w in &words {
        let mut last = ' ';
        for c in w.chars() {
            all += early(c) as usize;
            lost += (early(c) && !consonant(last) && last.combining_class() != 7) as usize;
            last = c;
        }
    }
    let visual = lost * 5 > all;
    for w in &mut words {
        let mut t: Vec<char> = w.chars().collect();
        let mut i = 0;
        while visual && i < t.len() {
            let end = if early(t[i]) { group(&t, i + 1) } else { i + 1 };
            t[i..end].rotate_left(1 % (end - i));
            i = end;
        }
        // An `r` that is a hook over the end of the next consonants.
        let hook = |t: &[char], i: usize| matches!((t[i], t.get(i + 1)), ('\u{930}', Some('\u{94D}')) | ('\u{9B0}', Some('\u{9CD}')) | ('\u{AB0}', Some('\u{ACD}')));
        for i in 1..t.len() {
            if !hook(&t, i) || t.get(i + 2).is_some_and(|c| consonant(*c)) {
                continue;
            }
            let from = (0..i).rev().find(|&j| group(&t, j) > j && t[group(&t, j)..i].iter().all(|c| indian(*c).is_some_and(|(_, at)| matches!(at, 1..=3 | 0x3E..=0x4C))) && (j == 0 || !joiner(t[j - 1])));
            if let Some(from) = from {
                t[from..i + 2].rotate_right(2);
            }
        }
        // The Thai and Lao `am` is often two shapes with a tone between them.
        for (ring, a, am) in [('\u{E4D}', '\u{E32}', '\u{E33}'), ('\u{ECD}', '\u{EB2}', '\u{EB3}')] {
            while let Some(i) = t.iter().position(|c| *c == ring) {
                let end = (i + 1..t.len()).find(|&j| t[j].combining_class() == 0 || t[j] == a);
                let Some(end) = end.filter(|&j| t[j] == a) else { break };
                t[end] = am;
                t.remove(i);
            }
        }
        **w = composed(&t.into_iter().collect::<String>());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::{Look, Word};

    /// The order of the characters on paper, by the algorithm of the page's own layout.
    fn paper(text: &str, base: bool) -> String {
        let (chars, levels): (Vec<char>, Vec<u8>) = (text.chars().collect(), rf_layout::bidi::levels(text, Some(base as u8)));
        let mut order: Vec<usize> = (0..chars.len()).collect();
        for level in (1..=levels.iter().copied().max().unwrap_or(0)).rev() {
            order.chunk_by_mut(|a, b| (levels[*a] >= level) == (levels[*b] >= level)).filter(|r| levels[r[0]] >= level).for_each(|r| r.reverse());
        }
        order.into_iter().map(|i| chars[i]).collect()
    }

    fn back(text: &str, base: bool) -> String {
        logical(text.chars().map(|c| Cell { text: c.into(), ..Cell::default() }).collect(), base).into_iter().map(|c| c.0.text).collect()
    }

    #[test]
    fn rows_are_written_as_they_were_typed() {
        for text in ["אבג דהו", "אבג 45 דהו", "הרכבת 2026 הגיעה (7), וגם PDF file. סוף", "מחיר 1,250.50 או 10% היום 7:30.", "وصل القطار رقم 2026 إلى", "بلیت ۱۲۵۰ است ۷:۳۰", "PDF ראשון", "א (Rustafari 0.1) ב", "א PDF (7) ב"] {
            assert_eq!(back(&paper(text, true), true), text);
        }
        for text in ["The word שלום עולם means peace.", "a שנת 2026 היא b", "only Latin, 45%"] {
            assert_eq!(back(&paper(text, false), false), text);
        }
    }

    /// Whatever comes out must look on paper as it did in the file, or the selection would lie over other letters.
    #[test]
    fn rows_look_as_they_did() {
        let mut dice = 7u64;
        let (mut same, mut all) = (0, 0);
        for _ in 0..4000 {
            let mut text = String::new();
            for _ in 0..3 + dice % 12 {
                dice ^= dice << 13;
                dice ^= dice >> 7;
                dice ^= dice << 17;
                text.push(['א', 'ב', 'ج', 'a', 'b', '1', '2', ' ', ' ', '.', ',', '-'][(dice >> 20) as usize % 12]);
            }
            for base in [false, true] {
                let seen = paper(&text, base);
                all += 1;
                same += (paper(&back(&seen, base), base) == seen) as usize;
            }
        }
        assert!(same * 100 > all * 97, "{same} of {all}");
    }

    #[test]
    fn shapes_are_letters() {
        assert_eq!("ﻻﺑﺔﬁ⼀︵ﷲ".chars().map(plain).collect::<String>(), "لابةfi一（الله");
        assert_eq!(composed("\u{627}\u{653}e\u{301}"), "آé");
    }

    #[test]
    fn brackets_decide_together() {
        let row = |t: &str| t.chars().map(|c| (Cell { text: c.into(), ..Cell::default() }, true)).collect::<Vec<_>>();
        let mut rows = [row("א)ב(ג"), row("«»")];
        brackets(&mut rows[..1]);
        assert_eq!(rows[0].iter().map(|c| &*c.0.text).collect::<String>(), "א(ב)ג");
        brackets(&mut rows);
        assert_eq!(rows[0].iter().map(|c| &*c.0.text).collect::<String>(), "א(ב)ג");
    }

    #[test]
    fn vowels_follow_their_consonants() {
        let fix = |texts: &[&str]| {
            let words = texts.iter().map(|t| Word { text: t.to_string(), at: 0.0 }).collect();
            let mut lines = [Line { at: (0.0, 0.0), way: (1.0, 0.0), size: 1.0, width: 1.0, look: Look::default(), rtl: false, down: false, words }];
            syllables(&mut lines);
            lines[0].words.iter().map(|w| w.text.clone()).collect::<Vec<_>>().join(" ")
        };
        assert_eq!(fix(&["िकताब", "िस्थित"]), "किताब स्थिति");
        // Already right.
        assert_eq!(fix(&["किताब", "स्थिति", "धर्म"]), "किताब स्थिति धर्म");
        assert_eq!(fix(&["धमर्", "नमी"]), "धर्म नमी");
        assert_eq!(fix(&["েকাথা"]), "কোথা");
        assert_eq!(fix(&["น\u{E4D}\u{E49}\u{E32}"]), "น้ำ");
    }
}
