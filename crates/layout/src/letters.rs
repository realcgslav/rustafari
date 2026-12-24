//! `text-transform`: wielkość liter z regułami języków, w których nie wystarczy zamiana znak po znaku.

use rf_css::style::TextTransform;

fn mark(c: char) -> bool {
    matches!(c, '\u{300}'..='\u{36F}' | '\u{483}'..='\u{487}' | '\u{591}'..='\u{5BD}' | '\u{610}'..='\u{61A}' | '\u{64B}'..='\u{65F}' | '\u{1AB0}'..='\u{1AFF}' | '\u{1DC0}'..='\u{1DFF}' | '\u{20D0}'..='\u{20FF}' | '\u{FE20}'..='\u{FE2F}')
}

fn quote(c: char) -> bool {
    matches!(c, '\'' | '’')
}

/// Czy litera za tekstem `before` zaczyna słowo.
fn begins(before: &str) -> bool {
    // Apostrof w środku słowa go nie dzieli, a cudzysłów przed słowem jest jeszcze poza nim.
    before.chars().rev().find(|&c| !mark(c) && !quote(c)).is_none_or(|c| !c.is_alphanumeric() && c != '·')
}

/// Zmienia wielkość liter w `out` od miejsca `from`. To, co stoi wcześniej, mówi tylko, czy słowo już trwa.
pub(crate) fn change(out: &mut String, from: usize, how: TextTransform, lang: Option<&str>) {
    let src = out.split_off(from);
    let mut parts = lang.unwrap_or_default().split(['-', '_']);
    let lang = parts.next().unwrap().to_ascii_lowercase();
    // Reguły języka dotyczą jego zwykłego pisma, a nie na przykład tureckiego zapisanego cyrylicą.
    let foreign = parts.next().is_some_and(|s| s.len() == 4 && !s.eq_ignore_ascii_case("latn") && lang != "el");
    let lang = if foreign { String::new() } else { lang };
    match how {
        TextTransform::Uppercase => match &*lang {
            "el" => greek(&src, out),
            "tr" | "az" => src.chars().for_each(|c| if c == 'i' { out.push('İ') } else { out.extend(c.to_uppercase()) }),
            "lt" => {
                let mut soft = false;
                for c in src.chars() {
                    // Kropkę dopisaną pod akcentem wielka litera traci.
                    if !(soft && c == '\u{307}') {
                        out.extend(c.to_uppercase());
                    }
                    soft = matches!(c, 'i' | 'j' | 'į');
                }
            }
            _ => src.chars().for_each(|c| out.extend(c.to_uppercase())),
        },
        TextTransform::Lowercase => lower(&src, &lang, out),
        TextTransform::Capitalize => {
            let mut rest = src.chars().peekable();
            while let Some(c) = rest.next() {
                // Litery w kółkach są symbolami.
                if !c.is_alphabetic() || matches!(c, 'Ⓐ'..='ⓩ') || !begins(out) {
                    out.push(c);
                } else if lang == "nl" && matches!(c, 'i' | 'I') && matches!(rest.peek(), Some('j' | 'J')) {
                    out.push_str("IJ");
                    rest.next();
                } else if matches!(&*lang, "tr" | "az") && c == 'i' {
                    out.push('İ');
                } else {
                    title(c, out);
                }
            }
        }
        _ => out.push_str(&src),
    }
}

/// Wielka litera na początku słowa. Dwuznaki i ligatury powiększają tylko pierwszą część.
fn title(c: char, out: &mut String) {
    let one = match c as u32 {
        v @ 0x1C4..=0x1CC => 0x1C5 + (v - 0x1C4) / 3 * 3,
        0x1F1..=0x1F3 => 0x1F2,
        v @ (0x1F80..=0x1FAF) => v | 8,
        v @ (0x1FB3 | 0x1FC3 | 0x1FF3) => v + 9,
        // Gruzińskie pismo nie ma wielkich liter na początku słów.
        v @ (0x10D0..=0x10FF) => v,
        _ => {
            let mut up = c.to_uppercase();
            out.extend(up.next());
            up.for_each(|c| out.extend(c.to_lowercase()));
            return;
        }
    };
    out.extend(char::from_u32(one));
}

fn lower(src: &str, lang: &str, out: &mut String) {
    let turkish = matches!(lang, "tr" | "az");
    let mut rest = src.chars().peekable();
    while let Some(c) = rest.next() {
        let next = rest.peek().copied();
        let above = matches!(next, Some('\u{300}' | '\u{301}' | '\u{303}'));
        match c {
            'Σ' => {
                let before = out.chars().rev().find(|&c| !mark(c) && !quote(c)).is_some_and(char::is_alphabetic);
                let after = rest.clone().find(|&c| !mark(c) && !quote(c)).is_some_and(char::is_alphabetic);
                out.push(if before && !after { 'ς' } else { 'σ' });
            }
            'İ' if turkish => out.push('i'),
            'I' if turkish && next == Some('\u{307}') => {
                rest.next();
                out.push('i');
            }
            'I' if turkish => out.push('ı'),
            'Ì' if lang == "lt" => out.push_str("i\u{307}\u{300}"),
            'Í' if lang == "lt" => out.push_str("i\u{307}\u{301}"),
            'Ĩ' if lang == "lt" => out.push_str("i\u{307}\u{303}"),
            'I' | 'J' | 'Į' if lang == "lt" && above => {
                out.extend(c.to_lowercase());
                out.push('\u{307}');
            }
            _ => out.extend(c.to_lowercase()),
        }
    }
}

/// Litera grecka bez znaków: wielka podstawa, akcent, dwie kropki i jota pod spodem.
fn bare(c: char) -> Option<(char, bool, bool, bool)> {
    let plain = |b: char| Some((b, true, false, false));
    match c as u32 {
        0x386 | 0x3AC => plain('Α'),
        0x388 | 0x3AD => plain('Ε'),
        0x389 | 0x3AE => plain('Η'),
        0x38A | 0x3AF => plain('Ι'),
        0x38C | 0x3CC => plain('Ο'),
        0x38E | 0x3CD => plain('Υ'),
        0x38F | 0x3CE => plain('Ω'),
        0x390 => Some(('Ι', true, true, false)),
        0x3B0 => Some(('Υ', true, true, false)),
        0x3AA | 0x3CA => Some(('Ι', false, true, false)),
        0x3AB | 0x3CB => Some(('Υ', false, true, false)),
        v @ 0x1F00..=0x1FFC => {
            let base = match v {
                0x1F00..=0x1F0F | 0x1F70..=0x1F71 | 0x1F80..=0x1F8F | 0x1FB0..=0x1FBC => 'Α',
                0x1F10..=0x1F1D | 0x1F72..=0x1F73 | 0x1FC8..=0x1FC9 => 'Ε',
                0x1F20..=0x1F2F | 0x1F74..=0x1F75 | 0x1F90..=0x1F9F | 0x1FC2..=0x1FCC => 'Η',
                0x1F30..=0x1F3F | 0x1F76..=0x1F77 | 0x1FD0..=0x1FDB => 'Ι',
                0x1F40..=0x1F4D | 0x1F78..=0x1F79 | 0x1FF8..=0x1FF9 => 'Ο',
                0x1FE4 | 0x1FE5 | 0x1FEC => 'Ρ',
                0x1F50..=0x1F5F | 0x1F7A..=0x1F7B | 0x1FE0..=0x1FEB => 'Υ',
                0x1F60..=0x1F6F | 0x1F7C..=0x1F7D | 0x1FA0..=0x1FAF | 0x1FF2..=0x1FFC => 'Ω',
                _ => return None,
            };
            let iota = matches!(v, 0x1F80..=0x1FAF | 0x1FB2..=0x1FB4 | 0x1FB7 | 0x1FBC | 0x1FC2..=0x1FC4 | 0x1FC7 | 0x1FCC | 0x1FF2..=0x1FF4 | 0x1FF7 | 0x1FFC);
            Some((base, true, matches!(v, 0x1FD2..=0x1FD3 | 0x1FD7 | 0x1FE2..=0x1FE3 | 0x1FE7), iota))
        }
        _ => None,
    }
}

/// Grecki tekst pisany wielkimi literami nie ma akcentów. Zostaje akcent samotnego spójnika „ή”.
fn greek(src: &str, out: &mut String) {
    let mut rest = src.chars().peekable();
    // Czy poprzednia samogłoska miała akcent, a nie miała kropek: wtedy ι i υ za nią czyta się osobno.
    let mut split = false;
    let mut letter = false;
    while let Some(c) = rest.next() {
        if letter && matches!(c, '\u{300}' | '\u{301}' | '\u{313}' | '\u{314}' | '\u{342}') {
            continue;
        }
        let alone = matches!(c, 'ή' | 'Ή') && !out.chars().next_back().is_some_and(char::is_alphabetic) && !rest.peek().is_some_and(|&c| c.is_alphabetic() || mark(c));
        if alone {
            out.push('Ή');
            (split, letter) = (false, false);
            continue;
        }
        let Some((base, accent, dots, iota)) = bare(c) else {
            let part = split && matches!(c, 'ι' | 'Ι' | 'υ' | 'Υ');
            match c {
                'ι' | 'Ι' if part => out.push('Ϊ'),
                'υ' | 'Υ' if part => out.push('Ϋ'),
                _ => out.extend(c.to_uppercase()),
            }
            (split, letter) = (false, c.is_alphabetic() || letter && mark(c));
            continue;
        };
        out.push(match base {
            'Ι' if dots => 'Ϊ',
            'Υ' if dots => 'Ϋ',
            b => b,
        });
        if iota {
            out.push('Ι');
        }
        (split, letter) = (accent && !dots, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jezyki() {
        let to = |before: &str, s: &str, how, lang| {
            let mut out = before.to_owned() + s;
            change(&mut out, before.len(), how, lang);
            out.split_off(before.len())
        };
        use TextTransform::{Capitalize, Lowercase, Uppercase};
        assert_eq!(to("", "ijsland it's 'raz' ǆ", Capitalize, Some("nl-NL")), "IJsland It's 'Raz' ǅ");
        assert_eq!((&*to("p", "ass", Capitalize, None), &*to("e\u{301}", "a", Capitalize, None)), ("ass", "a"));
        assert_eq!(to("", "καλημέρα Νεράιδα ή ευφυΐα", Uppercase, Some("el")), "ΚΑΛΗΜΕΡΑ ΝΕΡΑΪΔΑ Ή ΕΥΦΥΪΑ");
        assert_eq!((&*to("", "iı", Uppercase, Some("tr")), &*to("", "Iİ", Lowercase, Some("az"))), ("İI", "ıi"));
        assert_eq!(to("", "ΟΔΥΣΣΕΥΣ Σ", Lowercase, None), "οδυσσευς σ");
        assert_eq!((&*to("", "i\u{307}\u{300}", Uppercase, Some("lt")), &*to("", "Ì", Lowercase, Some("lt"))), ("I\u{300}", "i\u{307}\u{300}"));
    }
}
