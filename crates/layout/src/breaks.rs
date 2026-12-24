//! Miejsca, w których wolno złamać wiersz.

use rf_css::{
    Style,
    style::{LineBreak, WhiteSpace, WordBreak},
};
use std::ops::Range;
use swash::text::{ClusterBreak, Codepoint, LineBreak as Class, analyze, cluster::Boundary};

/// Znak, który łączy się z poprzednim, np. akcent nad literą.
fn extends(c: char) -> bool {
    matches!(c.cluster_break(), ClusterBreak::EX | ClusterBreak::SM | ClusterBreak::ZWJ)
}

/// Odstęp inny niż zwykła i twarda spacja, np. ideograficzny.
pub fn wide_space(c: char) -> bool {
    matches!(c, '\u{1680}' | '\u{2000}'..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}')
}

/// Znak, który ma udawać `c` przy szukaniu miejsc łamania: ideogram wolno od sąsiadów oddzielić, a litery nie.
/// `before` to poprzedni znak po takiej zamianie.
fn stand_in(c: char, before: char, s: &Style) -> char {
    const ID: char = '一';
    if extends(c) {
        return c;
    }
    let (loose, strict) = (s.rare.line_break == LineBreak::Loose, s.rare.line_break == LineBreak::Strict);
    let asian = s.locale.as_deref().is_some_and(|l| ["ja", "zh"].iter().any(|a| l.get(..2).is_some_and(|l| l.eq_ignore_ascii_case(a))));
    if s.rare.line_break != LineBreak::Auto && !strict {
        let free = match c {
            // Małe znaki kany i znak przedłużenia.
            _ if c.line_break() == Class::CJ => true,
            '〜' | '゠' => asian,
            '‐' | '–' => loose && before == ID,
            '々' | '〻' | 'ゝ' | 'ゞ' | 'ヽ' | 'ヾ' | '‥' | '…' => loose,
            '・' | '：' | '；' | '･' | '‼' | '⁇' | '⁈' | '⁉' | '！' | '？' => loose && asian,
            '°' | '‰' | '′' | '″' | '℃' | '％' | '￠' | '№' | '＄' | '￡' | '￥' | '€' | '¥' | '£' | '±' => loose && asian,
            _ => false,
        };
        if free {
            return ID;
        }
    }
    match s.word_break {
        WordBreak::BreakAll if c.is_alphanumeric() => ID,
        // Liczby zachowują własne reguły, np. „12-34” się nie łamie.
        WordBreak::KeepAll if c.is_alphabetic() => 'a',
        _ => c,
    }
}

/// Czy Chrome łamie wiersz między znakami ASCII `a` i `b`. Jest surowszy od Unicode: nie dzieli „C++”, `a/b` ani `x=y`.
/// `before` to znak przed nimi. Reguły odczytane z pomiaru wszystkich 8836 par.
fn ascii(before: char, a: char, b: char) -> Option<bool> {
    if !matches!((a, b), (' '..='~', '!'..='~')) {
        return None;
    }
    let closes = matches!(b, '!' | ')' | ',' | '.' | '/' | ':' | ';' | '?' | ']' | '}');
    Some(match a {
        ' ' => true,
        // Łącznik przed cyfrą może być minusem.
        '-' if b.is_ascii_digit() => before.is_ascii_alphanumeric(),
        '-' => !closes && b != '$',
        '?' => !closes && !matches!(b, '"' | '\''),
        '"' | '$' | '\'' | '(' | '/' | '<' | '@' | '[' | '^' | '_' | '`' | '{' => false,
        _ => !a.is_ascii_alphanumeric() && matches!(b, '(' | '<' | '[' | '{'),
    })
}

/// Dla każdego bajtu tekstu: czy wolno złamać wiersz przed znakiem, który się tam zaczyna.
/// `parts` to kolejne fragmenty tekstu i ich style.
pub fn allowed(text: &str, parts: &[(Range<usize>, &Style)]) -> Vec<bool> {
    let mut out = vec![false; text.len() + 1];
    let plain = |s: &Style| matches!(s.word_break, WordBreak::Normal | WordBreak::BreakWord) && matches!(s.rare.line_break, LineBreak::Auto | LineBreak::Anywhere);
    let swapped: Option<String> = parts.iter().any(|p| !plain(p.1)).then(|| {
        let mut left = parts.iter().peekable();
        let mut before = ' ';
        let swap = |(i, c): (usize, char)| {
            while left.next_if(|p| p.0.end <= i).is_some() {}
            before = left.peek().filter(|p| p.0.start <= i).map_or(c, |p| stand_in(c, before, p.1));
            before
        };
        text.char_indices().map(swap).collect()
    });
    let (mut before, mut last) = (' ', ' ');
    let shown = swapped.as_deref().unwrap_or(text);
    for ((i, c), (_, boundary)) in text.char_indices().zip(analyze(shown.chars())) {
        let known = ascii(before, last, c).filter(|_| swapped.is_none() || parts.iter().find(|p| p.0.contains(&i)).is_some_and(|p| p.1.word_break == WordBreak::KeepAll || plain(p.1)));
        out[i] = known.unwrap_or(matches!(boundary, Boundary::Line | Boundary::Mandatory));
        (before, last) = (last, c);
    }
    // Koniec poprzedniego fragmentu z `line-break: anywhere`.
    let mut free = usize::MAX;
    for (range, s) in parts {
        let (kept, anywhere) = (s.white_space == WhiteSpace::BreakSpaces, s.rare.line_break == LineBreak::Anywhere);
        if !kept && !anywhere {
            continue;
        }
        let mut before = None;
        for (i, c) in text[range.clone()].char_indices() {
            let at = range.start + i;
            // Na granicy fragmentów swobodne muszą być oba.
            if anywhere && (i > 0 || free == at) && (kept || !c.is_whitespace()) && !extends(c) && (before != Some('\u{200D}') || c.is_alphanumeric()) {
                out[at] = true;
            }
            // Zachowany odstęp zajmuje miejsce, więc wiersz może się złamać za każdym z osobna.
            if kept && (matches!(c, ' ' | '\t') || wide_space(c) && !matches!(c, '\u{2007}' | '\u{202F}')) {
                out[at + c.len_utf8()] = true;
            }
            before = Some(c);
        }
        if anywhere {
            free = range.end;
        }
    }
    out
}
