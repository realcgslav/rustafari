//! Miejsca, w których wolno złamać wiersz.

use rf_css::{
    Style,
    style::{LineBreak, WhiteSpace, WordBreak},
};
use std::ops::Range;
use swash::text::{Category, ClusterBreak, Codepoint, LineBreak as Class};

/// Znak, który łączy się z poprzednim, np. akcent nad literą.
fn extends(c: char) -> bool {
    matches!(c.cluster_break(), ClusterBreak::EX | ClusterBreak::SM | ClusterBreak::ZWJ)
}

/// Odstęp inny niż zwykła i twarda spacja, np. ideograficzny.
pub fn wide_space(c: char) -> bool {
    matches!(c, '\u{1680}' | '\u{2000}'..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}')
}

fn chinese_or_japanese(s: &Style) -> bool {
    let Some(tag) = s.locale.as_deref() else { return false };
    let mut parts = tag.split('-');
    let main = parts.next().unwrap_or_default();
    // Another script may be named: `ja-Latn`.
    let named = |list: &[&str], s: &str| list.iter().any(|a| s.eq_ignore_ascii_case(a));
    match parts.next().filter(|s| s.len() == 4) {
        Some(script) => named(&["jpan", "hans", "hant", "hani", "hira", "kana", "hrkt", "bopo", "yiii"], script),
        None => named(&["ja", "zh", "yi", "ii"], main),
    }
}

/// Whether white space with a line feed, which starts `rest`, disappears instead of becoming a space.
/// Unlike Chrome we follow the specification here: text without spaces between words may be wrapped in the source.
pub fn vanishes(text: &str, rest: &str, s: &Style) -> bool {
    const ZWSP: char = '\u{200B}';
    let space = |c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0C');
    let end = rest.find(|c| !space(c)).unwrap_or(rest.len());
    let seen = |c: &char| *c == ZWSP || !rf_text::ignorable(*c);
    let (before, next) = (text.chars().rev().find(seen), rest[end..].chars().find(seen));
    if before.is_none_or(|c| c < ZWSP) && next.is_none_or(|c| c < ZWSP) || !rest[..end].contains('\n') {
        return false;
    }
    let (Some(a), Some(b)) = (before, next) else { return before == Some(ZWSP) };
    let mark = |c: char| rf_text::broad(c) && c != '\u{3000}' && matches!(c.category(), Category::ConnectorPunctuation | Category::DashPunctuation | Category::OpenPunctuation | Category::ClosePunctuation | Category::InitialPunctuation | Category::FinalPunctuation | Category::OtherPunctuation);
    a == ZWSP || b == ZWSP || rf_text::broad(a) && rf_text::broad(b) || chinese_or_japanese(s) && (mark(a) || mark(b))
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
        _ if rf_text::broad(c) => Side::Other,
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

/// The class that a style gives to a character: an ideograph may be parted from its neighbours, a letter may not.
/// `before` is the class of the character before it, already changed.
fn styled(c: char, class: Class, before: Class, s: &Style) -> Class {
    let (loose, strict) = (s.rare.line_break == LineBreak::Loose, s.rare.line_break == LineBreak::Strict);
    if s.rare.line_break != LineBreak::Auto && !strict {
        let asian = || chinese_or_japanese(s);
        let free = match c {
            // Small kana and the mark of a long vowel.
            _ if class == Class::CJ => true,
            '〜' | '゠' => asian(),
            '‐' | '–' => loose && before == Class::ID,
            '々' | '〻' | 'ゝ' | 'ゞ' | 'ヽ' | 'ヾ' | '‥' | '…' => loose,
            '・' | '：' | '；' | '･' | '‼' | '⁇' | '⁈' | '⁉' | '！' | '？' => loose && asian(),
            '°' | '‰' | '′' | '″' | '℃' | '％' | '￠' | '№' | '＄' | '￡' | '￥' | '€' | '¥' | '£' | '±' => loose && asian(),
            _ => false,
        };
        if free {
            return Class::ID;
        }
    }
    match s.word_break {
        WordBreak::BreakAll if c.is_alphanumeric() => Class::ID,
        // Numbers keep their own rules: “12-34” stays whole.
        // Without a dictionary only marks like U+200B divide Thai and its neighbours.
        WordBreak::Manual if class == Class::SA => Class::AL,
        WordBreak::KeepAll if c.is_alphabetic() => Class::AL,
        _ => class,
    }
}

/// Letters of Brahmic scripts which are written in syllables without spaces, and signs that join them.
#[derive(Clone, Copy, PartialEq)]
enum Syllable {
    Letter,
    /// Belongs to the letter behind it.
    Prefix,
    Virama,
    /// A virama which joins its syllable to the one before.
    Final,
}

fn syllable(c: char) -> Option<Syllable> {
    use Syllable::*;
    Some(match c as u32 {
        ..0x1B05 => return None,
        0x1B05..=0x1B33 | 0x1B45..=0x1B4C | 0x1B50..=0x1B59 | 0x1BC0..=0x1BE5 | 0xA984..=0xA9B2 | 0xA9D0..=0xA9D9 | 0xAA00..=0xAA28 | 0xAA50..=0xAA59 => Letter,
        0x1B44 | 0xA9C0 | 0x11046 | 0x1134D => Virama,
        0x1BF2 | 0x1BF3 => Final,
        0x11003 | 0x11004 => Prefix,
        0x11005..=0x11037 | 0x11066..=0x1106F | 0x11071 | 0x11072 | 0x11075 => Letter,
        0x11305..=0x11339 | 0x11350 | 0x1135E..=0x11361 => Letter,
        _ => return None,
    })
}

/// What stands before a place in the text.
struct Left {
    /// The last character other than a space and a mark.
    class: Class,
    char: char,
    /// Whether spaces separate it from the place.
    spaced: bool,
    /// The class before `class`, `SP` for a space.
    earlier: Class,
    /// Inside a number, or right behind the bracket which closes it.
    number: Option<bool>,
    /// Whether the count of flag letters is odd.
    flag: bool,
    /// An opening quotation mark.
    quote: bool,
    virama: bool,
    joiner: bool,
    /// Whether an East Asian character stands right before the last one.
    after_wide: bool,
}

/// The class from Unicode, resolved as in rule LB1.
fn class_of(c: char) -> Class {
    match c {
        // Newer than our tables.
        '\u{2010}' => Class::HY,
        '\u{1BF2}' | '\u{1BF3}' => Class::CM,
        _ if syllable(c).is_some_and(|s| matches!(s, Syllable::Letter | Syllable::Prefix)) => Class::ID,
        _ => match c.line_break() {
            Class::AI | Class::SG | Class::XX => Class::AL,
            Class::SA if extends(c) => Class::CM,
            class => class,
        },
    }
}

impl Left {
    /// The rules of UAX #14, version 16, for a break before `c`. `rest` follows `c`.
    fn breaks(&self, class: Class, c: char, rest: &str) -> bool {
        use Class::*;
        let a = self.class;
        let hard = |c| matches!(c, BK | CR | LF | NL);
        let letter = |c| matches!(c, AL | HL);
        // The next character which isn't a mark.
        let ahead = || rest.chars().map(|c| (c, class_of(c))).find(|c| !matches!(c.1, CM | ZWJ));
        // A width of an ideograph matters to quotation marks and brackets.
        let wide = |c: char| rf_text::broad(c) || matches!(c as u32, 0x1100..=0x115F | 0xA960..=0xA97F | 0xAC00..=0xD7A3 | 0x1F300..=0x1FAFF);
        if hard(a) && !self.spaced {
            return !(a == CR && class == LF);
        }
        if hard(class) || matches!(class, SP | ZW) {
            return false;
        }
        // A mark stays with its letter. Without one it is a letter itself.
        let class = match class {
            CM | ZWJ if self.spaced || a == ZW => AL,
            CM | ZWJ => return false,
            SA => AL,
            class => class,
        };
        if a == ZW {
            return true;
        }
        if self.joiner && !self.spaced {
            return false;
        }
        let closing = || c.category() == Category::FinalPunctuation;
        if class == WJ || !self.spaced && matches!(a, WJ | GL) || class == GL && !self.spaced && !matches!(a, BA | HY) {
            return false;
        }
        if matches!(class, CL | CP | EX | SY) || a == OP || self.quote {
            return false;
        }
        if class == QU && closing() && ahead().is_none_or(|n| hard(n.1) || matches!(n.1, SP | GL | WJ | CL | QU | CP | EX | IS | SY | ZW)) {
            return false;
        }
        if class == IS {
            return self.spaced && ahead().is_some_and(|n| n.1 == NU);
        }
        if matches!((a, class), (CL | CP, NS | CJ) | (B2, B2)) {
            return false;
        }
        if self.spaced {
            return true;
        }
        if class == QU && (c.category() != Category::InitialPunctuation || !wide(self.char) || ahead().is_none_or(|n| !wide(n.0)))
            || a == QU && (self.char.category() != Category::FinalPunctuation || !wide(c) || !self.after_wide)
        {
            return false;
        }
        if a == CB || class == CB {
            return true;
        }
        if a == HY && letter(class) && (hard(self.earlier) || matches!(self.earlier, SP | ZW | CB | GL)) {
            return false;
        }
        if matches!(class, BA | HY | NS | CJ | IN) || a == BB {
            return false;
        }
        if self.earlier == HL && class != HL && (a == HY || a == BA && !wide(self.char)) || a == SY && class == HL {
            return false;
        }
        match (syllable(self.char), syllable(c)) {
            (Some(Syllable::Prefix), Some(_)) => return false,
            (Some(Syllable::Letter), Some(Syllable::Letter)) => return !self.virama && ahead_is_final(rest) != Some(true),
            _ => {}
        }
        let korean = |c| matches!(c, JL | JV | JT | H2 | H3);
        let kept = match (a, class) {
            (AL | HL, NU) | (NU, AL | HL) | (PR, ID | EB | EM) | (ID | EB | EM, PO) => true,
            (PR | PO, AL | HL) | (AL | HL, PR | PO) => true,
            (NU | SY | IS, NU) if self.number == Some(true) => true,
            (HY | IS | PR | PO, NU) => true,
            (_, PR | PO) if self.number.is_some() => true,
            (PR | PO, OP) => {
                let mut after = rest.chars().map(class_of).filter(|c| !matches!(c, CM | ZWJ));
                matches!((after.next(), after.next()), (Some(NU), _) | (Some(IS), Some(NU)))
            }
            (JL, JL | JV | H2 | H3) | (JV | H2, JV | JT) | (JT | H3, JT) => true,
            (_, PO) if korean(a) => true,
            (PR, _) if korean(class) => true,
            (AL | HL | IS, AL | HL) => true,
            (AL | HL | NU, OP) => !wide(c),
            (CP, AL | HL | NU) => !wide(self.char),
            (RI, RI) => self.flag,
            (EB, EM) => true,
            (_, EM) => self.char as u32 >= 0x1F000 && self.char.category() == Category::Unassigned,
            _ => false,
        };
        !kept
    }

    fn step(&mut self, class: Class, c: char) {
        use Class::*;
        let marks = matches!(class, CM | ZWJ);
        self.joiner = class == ZWJ;
        if marks && !self.spaced && !matches!(self.class, BK | CR | LF | NL | ZW) {
            self.virama |= syllable(c) == Some(Syllable::Virama);
            return;
        }
        if class == SP {
            self.spaced = true;
            self.number = None;
            return;
        }
        let class = if marks || class == SA { AL } else { class };
        let earlier = if self.spaced { SP } else { self.class };
        let start = matches!(earlier, BK | CR | LF | NL | OP | QU | GL | SP | ZW);
        *self = Left {
            quote: class == QU && start && c.category() == Category::InitialPunctuation,
            number: match class {
                NU => Some(true),
                SY | IS if self.number == Some(true) => Some(true),
                CL | CP if self.number == Some(true) => Some(false),
                _ => None,
            },
            flag: class == RI && !(earlier == RI && self.flag),
            after_wide: earlier != SP && rf_text::broad(self.char),
            class,
            char: c,
            earlier,
            spaced: false,
            virama: false,
            joiner: self.joiner,
        };
    }
}

/// Whether the next letter ends the syllable with a sign that joins it to the one before.
fn ahead_is_final(rest: &str) -> Option<bool> {
    rest.chars().map(syllable).find(|s| *s != None).flatten().map(|s| s == Syllable::Final)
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

/// For every byte of the text: whether a line may break before the character that starts there.
/// `parts` are successive ranges of the text and their styles.
pub fn allowed(text: &str, parts: &[(Range<usize>, &Style)]) -> Vec<bool> {
    let mut out = vec![false; text.len() + 1];
    let mut styles = parts.iter().peekable();
    let mut left = Left { class: Class::BK, char: '\n', spaced: false, earlier: Class::BK, number: None, flag: false, quote: false, virama: false, joiner: false, after_wide: false };
    let (mut before, mut last) = (' ', ' ');
    // Where the text of a language without spaces started.
    let mut solid: Option<usize> = None;
    let special = |s: &Style| s.word_break != WordBreak::Normal || s.rare.line_break != LineBreak::Auto;
    let plain = !parts.iter().any(|p| special(p.1));
    for (i, c) in text.char_indices() {
        // Inside a plain word nothing changes from letter to letter.
        if plain && [before, last, c].iter().all(char::is_ascii_lowercase) {
            (before, last, left.char) = (last, c, c);
            continue;
        }
        let mut class = class_of(c);
        while styles.next_if(|p| p.0.end <= i).is_some() {}
        let mut known = ascii(before, last, c);
        if let Some(s) = styles.peek().filter(|p| p.0.start <= i).map(|p| p.1)
            && special(s)
        {
            class = styled(c, class, left.class, s);
            // The table stays where the style changes nothing.
            known = known.filter(|_| match s.word_break {
                WordBreak::BreakAll => !c.is_alphanumeric() && !last.is_alphanumeric(),
                WordBreak::KeepAll | WordBreak::Manual => true,
                _ => matches!(s.rare.line_break, LineBreak::Auto | LineBreak::Anywhere),
            });
        }
        // The placeholder of a replaced element or another box. A line may break beside it, whatever its neighbour.
        let boxed = |i: usize, c: char| c == '\u{FFFC}' && !parts.iter().any(|p| p.0.contains(&i));
        let known = known.or_else(|| {
            let glued = |c: char| c != '\u{A0}' && matches!(class_of(c), Class::GL | Class::WJ | Class::ZWJ | Class::SP | Class::ZW | Class::BK | Class::LF);
            (c == '\u{FFFC}' && boxed(i, c) && !glued(last) || last == '\u{FFFC}' && boxed(i - last.len_utf8(), last) && !glued(c)).then_some(true)
        });
        out[i] = i > 0 && known.unwrap_or_else(|| left.breaks(class, c, &text[i + c.len_utf8()..]));
        let inside = class == Class::SA || solid.is_some() && class == Class::CM;
        if let Some(from) = solid.filter(|_| !inside) {
            rf_text::words(&text[from..i]).into_iter().for_each(|k| out[from + k] = true);
        }
        solid = inside.then(|| solid.unwrap_or(i));
        left.step(class, c);
        (before, last) = (last, c);
    }
    if let Some(from) = solid {
        rf_text::words(&text[from..]).into_iter().for_each(|k| out[from + k] = true);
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
            if anywhere && (i > 0 || free == at) && (kept || !matches!(c, ' ' | '\t' | '\n' | '\u{3000}')) && !extends(c) && (before != Some('\u{200D}') || c.is_alphanumeric()) {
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Marks the breaks that Unicode allows.
    fn show(text: &str) -> String {
        let mut left = Left { class: Class::BK, char: '\n', spaced: false, earlier: Class::BK, number: None, flag: false, quote: false, virama: false, joiner: false, after_wide: false };
        let mut out = String::new();
        for (i, c) in text.char_indices() {
            if i > 0 && left.breaks(class_of(c), c, &text[i + c.len_utf8()..]) {
                out.push('|');
            }
            left.step(class_of(c), c);
            out.push(c);
        }
        out
    }

    /// Picked from LineBreakTest.txt for Unicode 16. In the whole file (16,672 cases) only signs that join
    /// syllables without any syllable and a few Balinese symbols come out different.
    #[test]
    fn unicode() {
        for text in [
            "The |(quick) |“brown” |fox |can’t |jump |32.3 |feet, |right?",
            "«Je |parle » |1.234,56 |€ |$(12.35) |-5",
            "中|文”|中|文|「中」|文、|文",
            "가|나|다|각|ᄀ\u{1161}\u{11A8}",
            "🇵🇱|🇩🇪|👩\u{200D}🚀|👍🏽",
            "a\u{2060}b\u{A0}c\u{200B}|d|—|e",
            "ab-|cd |-ef |co-|op",
            "ꦱ|ꦧ|ꦤ\u{A9C0}ꦲꦸ",
        ] {
            assert_eq!(show(&text.replace('|', "")), text);
        }
    }
}
