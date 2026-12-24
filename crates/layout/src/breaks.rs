//! Miejsca, w których wolno złamać wiersz.

use rf_css::{
    Style,
    style::{LineBreak, WhiteSpace, WordBreak},
};
use std::ops::Range;
use swash::text::{Category, ClusterBreak, Codepoint, LineBreak as Class, analyze, cluster::Boundary};

/// Znak, który łączy się z poprzednim, np. akcent nad literą.
fn extends(c: char) -> bool {
    matches!(c.cluster_break(), ClusterBreak::EX | ClusterBreak::SM | ClusterBreak::ZWJ)
}

/// Odstęp inny niż zwykła i twarda spacja, np. ideograficzny.
pub fn wide_space(c: char) -> bool {
    matches!(c, '\u{1680}' | '\u{2000}'..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}')
}

/// Whether the character has an East Asian width of F, W or H and isn't Hangul.
pub fn broad(c: char) -> bool {
    matches!(c as u32, 0x2E80..=0x303E | 0x3041..=0x312F | 0x3190..=0x31FF | 0x3220..=0x325F | 0x3280..=0x4DBF | 0x4E00..=0xA4CF
        | 0xF900..=0xFAFF | 0xFE10..=0xFE19 | 0xFE30..=0xFE6F | 0xFF01..=0xFF9F | 0xFFE0..=0xFFEE | 0x16FE0..=0x18DFF | 0x1B000..=0x1B2FF | 0x20000..=0x3FFFD)
}

fn chinese_or_japanese(s: &Style) -> bool {
    s.locale.as_deref().is_some_and(|l| ["ja", "zh", "yi"].iter().any(|a| l.get(..2).is_some_and(|l| l.eq_ignore_ascii_case(a))))
}

/// Whether white space with a line feed, which starts `rest`, disappears instead of becoming a space.
/// Unlike Chrome we follow the specification here: text without spaces between words may be wrapped in the source.
pub fn vanishes(before: Option<char>, rest: &str, s: &Style) -> bool {
    const ZWSP: char = '\u{200B}';
    let space = |c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0C');
    let end = rest.find(|c| !space(c)).unwrap_or(rest.len());
    let next = rest[end..].chars().next();
    if before.is_none_or(|c| c < ZWSP) && next.is_none_or(|c| c < ZWSP) || !rest[..end].contains('\n') {
        return false;
    }
    let (Some(a), Some(b)) = (before, next) else { return before == Some(ZWSP) };
    let mark = |c: char| broad(c) && c != '\u{3000}' && matches!(c.category(), Category::ConnectorPunctuation | Category::DashPunctuation | Category::OpenPunctuation | Category::ClosePunctuation | Category::InitialPunctuation | Category::FinalPunctuation | Category::OtherPunctuation);
    a == ZWSP || b == ZWSP || broad(a) && broad(b) || chinese_or_japanese(s) && (mark(a) || mark(b))
}

/// Places in the text where an ideograph meets a letter or a digit, if the style of both puts a gap there.
pub fn autospaces(text: &str, parts: &[(Range<usize>, &Style)], along: impl Fn(&Style) -> bool) -> Vec<usize> {
    #[derive(Clone, Copy, PartialEq)]
    enum Side {
        Ideograph,
        Letter,
        Digit,
        Other,
    }
    let side = |c: char| match c.category() {
        _ if matches!(c as u32, 0x3041..=0x30FF | 0x31C0..=0x31FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x3FFFD | 0x3005..=0x3007) && c != '・' && c != '゠' => Side::Ideograph,
        _ if broad(c) => Side::Other,
        Category::UppercaseLetter | Category::LowercaseLetter | Category::TitlecaseLetter | Category::ModifierLetter | Category::OtherLetter => Side::Letter,
        Category::DecimalNumber => Side::Digit,
        _ => Side::Other,
    };
    let mut out = Vec::new();
    let mut last = (Side::Other, (false, false), usize::MAX);
    for (range, s) in parts {
        let wants = if along(s) { s.rare.autospace } else { (false, false) };
        if last.2 != range.start {
            last.0 = Side::Other;
        }
        for (i, c) in text[range.clone()].char_indices() {
            if extends(c) {
                continue;
            }
            let now = side(c);
            let on = (wants.0 && last.1.0, wants.1 && last.1.1);
            let meets = |a, b| (last.0, now) == (a, b) || (last.0, now) == (b, a);
            if on.0 && meets(Side::Ideograph, Side::Letter) || on.1 && meets(Side::Ideograph, Side::Digit) {
                out.push(range.start + i);
            }
            (last.0, last.1) = (now, wants);
        }
        last.2 = range.end;
    }
    out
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
