//! Algorytm dwukierunkowy Unicode (UAX #9): poziomy znaków i kolejność na ekranie.
//! Poziom parzysty oznacza pismo od lewej, nieparzysty od prawej.

use swash::text::{BidiClass as C, Codepoint};

const MAX: u8 = 125;

/// Czy tekst może zawierać coś innego niż pismo od lewej do prawej.
pub fn needed(text: &str) -> bool {
    // Wszystkie znaki pism od prawej i sterujące leżą od U+0590, więc zwykły tekst odpada po jednym porównaniu.
    text.chars().any(|c| c >= '\u{590}' && matches!(c.bidi_class(), C::R | C::AL | C::AN | C::RLE | C::RLO | C::RLI | C::LRE | C::LRO | C::LRI | C::FSI))
}

/// Kierunek pierwszego silnego znaku poza izolowanymi fragmentami. Prawda to pismo od prawej.
fn first_strong(classes: &[C]) -> Option<bool> {
    let mut depth = 0;
    for c in classes {
        match c {
            C::LRI | C::RLI | C::FSI => depth += 1,
            C::PDI if depth > 0 => depth -= 1,
            C::B => return None,
            C::L if depth == 0 => return Some(false),
            C::R | C::AL if depth == 0 => return Some(true),
            _ => {}
        }
    }
    None
}

/// Poziomy kolejnych znaków. `base` to poziom akapitu, a bez niego decyduje pierwszy silny znak.
pub fn levels(text: &str, base: Option<u8>) -> Vec<u8> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::with_capacity(chars.len());
    for part in chars.split_inclusive(|c| c.bidi_class() == C::B) {
        let classes: Vec<C> = part.iter().map(|c| c.bidi_class()).collect();
        let base = base.unwrap_or_else(|| first_strong(&classes).unwrap_or(false) as u8);
        out.extend(paragraph(part, classes, base));
    }
    out
}

fn isolate(c: C) -> bool {
    matches!(c, C::LRI | C::RLI | C::FSI)
}

/// Znaki, które po ustaleniu poziomów przestają się liczyć.
fn removed(c: C) -> bool {
    matches!(c, C::RLE | C::LRE | C::RLO | C::LRO | C::PDF | C::BN)
}

fn side(level: u8) -> C {
    if level % 2 == 1 { C::R } else { C::L }
}

fn paragraph(chars: &[char], original: Vec<C>, base: u8) -> Vec<u8> {
    let n = chars.len();
    let mut class = original.clone();
    let mut level = vec![base; n];
    // Dla każdego otwarcia izolacji jej zamknięcie.
    let mut close: Vec<Option<usize>> = vec![None; n];
    let mut closes = vec![false; n];
    let mut open = Vec::new();
    for (i, c) in original.iter().enumerate() {
        if isolate(*c) {
            open.push(i);
        } else if *c == C::PDI
            && let Some(o) = open.pop()
        {
            (close[o], closes[i]) = (Some(i), true);
        }
    }

    // X1–X8: poziomy jawne.
    let mut stack: Vec<(u8, Option<C>, bool)> = vec![(base, None, false)];
    let (mut lost_isolates, mut lost_embeds, mut isolates) = (0, 0, 0);
    for i in 0..n {
        let (at, force, _) = stack[stack.len() - 1];
        let next = |right: bool| if (at % 2 == 1) == right { at + 2 } else { at + 1 };
        let c = original[i];
        level[i] = at;
        match c {
            C::RLE | C::LRE | C::RLO | C::LRO => {
                let new = next(matches!(c, C::RLE | C::RLO));
                if new <= MAX && lost_isolates == 0 && lost_embeds == 0 {
                    let force = match c {
                        C::RLO => Some(C::R),
                        C::LRO => Some(C::L),
                        _ => None,
                    };
                    stack.push((new, force, false));
                } else if lost_isolates == 0 {
                    lost_embeds += 1;
                }
            }
            C::RLI | C::LRI | C::FSI => {
                class[i] = force.unwrap_or(c);
                let right = c == C::RLI || c == C::FSI && first_strong(&original[i + 1..close[i].unwrap_or(n)]).unwrap_or(false);
                let new = next(right);
                if new <= MAX && lost_isolates == 0 && lost_embeds == 0 {
                    isolates += 1;
                    stack.push((new, None, true));
                } else {
                    lost_isolates += 1;
                }
            }
            C::PDI => {
                if lost_isolates > 0 {
                    lost_isolates -= 1;
                } else if isolates > 0 {
                    lost_embeds = 0;
                    while !stack.pop().is_some_and(|s| s.2) {}
                    isolates -= 1;
                }
                let (at, force, _) = stack[stack.len() - 1];
                level[i] = at;
                class[i] = force.unwrap_or(c);
            }
            C::PDF => {
                if lost_isolates > 0 {
                } else if lost_embeds > 0 {
                    lost_embeds -= 1;
                } else if stack.len() > 1 && !stack[stack.len() - 1].2 {
                    stack.pop();
                }
            }
            C::B => level[i] = base,
            C::BN => {}
            _ => class[i] = force.unwrap_or(c),
        }
    }

    // X10: ciągi o jednym poziomie, połączone ponad izolowanymi fragmentami.
    let kept: Vec<usize> = (0..n).filter(|&i| !removed(original[i])).collect();
    let mut runs: Vec<Vec<usize>> = Vec::new();
    for &i in &kept {
        match runs.last_mut() {
            Some(r) if level[r[0]] == level[i] => r.push(i),
            _ => runs.push(vec![i]),
        }
    }
    let mut starts = vec![usize::MAX; n];
    runs.iter().enumerate().for_each(|(r, run)| starts[run[0]] = r);
    let mut resolved = level.clone();
    for r in 0..runs.len() {
        if closes[runs[r][0]] {
            continue;
        }
        let mut seq = runs[r].clone();
        while let Some(end) = seq.last().and_then(|&l| close[l]).filter(|_| isolate(original[*seq.last().unwrap()]))
            && starts[end] != usize::MAX
        {
            seq.extend(&runs[starts[end]]);
        }
        let own = level[seq[0]];
        let near = |i: Option<&usize>| i.map_or(base, |&i| level[i]);
        let first = kept.partition_point(|&k| k < seq[0]);
        let last = *seq.last().unwrap();
        let before = near(first.checked_sub(1).and_then(|i| kept.get(i)));
        let after = if isolate(original[last]) && close[last].is_none() { base } else { near(kept.get(kept.partition_point(|&k| k <= last))) };
        sequence(chars, &original, &class, &seq, own, side(before.max(own)), side(after.max(own)), &mut resolved);
    }

    // L1: odstępy przed końcem akapitu i przy tabulatorach wracają do poziomu akapitu.
    let mut trailing = true;
    for i in (0..n).rev() {
        match original[i] {
            C::B | C::S => trailing = true,
            C::WS | C::FSI | C::LRI | C::RLI | C::PDI => {}
            c if removed(c) => {}
            _ => trailing = false,
        }
        if trailing {
            resolved[i] = base;
        }
    }
    // Znaki pominięte dołączają do poprzednich, żeby nie dzieliły tekstu.
    for i in 1..n {
        if removed(original[i]) && !trailing_at(&original, i) {
            resolved[i] = resolved[i - 1];
        }
    }
    resolved
}

fn trailing_at(classes: &[C], i: usize) -> bool {
    classes[i..].iter().find(|c| !removed(**c) && !matches!(c, C::WS | C::FSI | C::LRI | C::RLI | C::PDI)).is_none_or(|c| matches!(c, C::B | C::S))
}

/// Reguły W, N i I dla jednego ciągu.
#[allow(clippy::too_many_arguments)]
fn sequence(chars: &[char], original: &[C], class: &[C], seq: &[usize], level: u8, sos: C, eos: C, out: &mut [u8]) {
    let n = seq.len();
    let mut t: Vec<C> = seq.iter().map(|&i| class[i]).collect();
    // W1–W3.
    let (mut prev, mut strong) = (sos, sos);
    for c in &mut t {
        if *c == C::NSM {
            *c = if isolate(prev) || prev == C::PDI { C::ON } else { prev };
        }
        prev = *c;
        match *c {
            C::L | C::R | C::AL => strong = *c,
            C::EN if strong == C::AL => *c = C::AN,
            _ => {}
        }
    }
    t.iter_mut().filter(|c| **c == C::AL).for_each(|c| *c = C::R);
    // W4: jeden separator między liczbami.
    for i in 1..n.saturating_sub(1) {
        t[i] = match (t[i - 1], t[i], t[i + 1]) {
            (C::EN, C::ES | C::CS, C::EN) => C::EN,
            (C::AN, C::CS, C::AN) => C::AN,
            (_, c, _) => c,
        };
    }
    // W5–W6: znaki walut i procentów przy liczbach.
    let mut i = 0;
    while i < n {
        if t[i] == C::ET {
            let end = (i..n).find(|&k| t[k] != C::ET).unwrap_or(n);
            let number = i > 0 && t[i - 1] == C::EN || t.get(end) == Some(&C::EN);
            t[i..end].fill(if number { C::EN } else { C::ON });
            i = end;
        } else {
            if matches!(t[i], C::ES | C::CS) {
                t[i] = C::ON;
            }
            i += 1;
        }
    }
    // W7.
    let mut strong = sos;
    for c in &mut t {
        match *c {
            C::L | C::R => strong = *c,
            C::EN if strong == C::L => *c = C::L,
            _ => {}
        }
    }

    let e = side(level);
    let strong_of = |c: C| match c {
        C::L => Some(C::L),
        C::R | C::EN | C::AN => Some(C::R),
        _ => None,
    };
    // N0: nawiasy dostają kierunek zawartości.
    let mut pairs = Vec::new();
    let mut open: Vec<(char, usize)> = Vec::new();
    for (k, &i) in seq.iter().enumerate().filter(|(k, _)| t[*k] == C::ON) {
        // Nawiasy kątowe mają dwa równoważne zapisy.
        let same = |c: char| match c { '\u{2329}' => '\u{3008}', '\u{232A}' => '\u{3009}', c => c };
        if let Some(c) = chars[i].closing_bracket() {
            if open.len() == 63 {
                break;
            }
            open.push((same(c), k));
        } else if chars[i].opening_bracket().is_some()
            && let Some(o) = open.iter().rposition(|o| o.0 == same(chars[i]))
        {
            pairs.push((open[o].1, k));
            open.truncate(o);
        }
    }
    pairs.sort_unstable();
    for (a, b) in pairs {
        let mut inside = t[a + 1..b].iter().filter_map(|&c| strong_of(c)).peekable();
        if inside.peek().is_none() {
            continue;
        }
        let new = if inside.any(|c| c == e) {
            e
        } else {
            let before = t[..a].iter().rev().find_map(|&c| strong_of(c)).unwrap_or(sos);
            if before == e { e } else { before }
        };
        for k in [a, b] {
            t[k] = new;
            let marks = seq[k + 1..].iter().take_while(|&&i| original[i] == C::NSM).count();
            t[k + 1..k + 1 + marks].fill(new);
        }
    }
    // N1–N2: znaki neutralne między dwoma o tym samym kierunku przejmują go.
    let mut i = 0;
    while i < n {
        if strong_of(t[i]).is_some() {
            i += 1;
            continue;
        }
        let end = (i..n).find(|&k| strong_of(t[k]).is_some()).unwrap_or(n);
        let before = if i == 0 { sos } else { strong_of(t[i - 1]).unwrap() };
        let after = t.get(end).map_or(eos, |&c| strong_of(c).unwrap());
        t[i..end].fill(if before == after { before } else { e });
        i = end;
    }
    // I1–I2.
    for (c, &i) in t.iter().zip(seq) {
        out[i] = level + match (level % 2, c) {
            (0, C::R) => 1,
            (0, C::AN | C::EN) => 2,
            (1, C::L | C::AN | C::EN) => 1,
            _ => 0,
        };
    }
}

/// Tekst jednego wiersza pocięty na kawałki od lewej do prawej, każdy z kierunkiem (`true` to od prawej).
pub fn pieces(text: &str, rtl: bool) -> Vec<(&str, bool)> {
    let levels = levels(text, Some(rtl as u8));
    let (mut parts, mut start) = (Vec::new(), 0);
    let ends = text.char_indices().map(|c| c.0).skip(1).chain([text.len()]);
    for (i, end) in ends.enumerate().take(levels.len()) {
        if levels.get(i + 1) != Some(&levels[i]) {
            parts.push((levels[i], &text[start..end]));
            start = end;
        }
    }
    visual(&parts.iter().map(|p| p.0).collect::<Vec<_>>()).into_iter().map(|i| (parts[i].1, parts[i].0 % 2 == 1)).collect()
}

/// L2: kolejność na ekranie elementów o podanych poziomach.
pub fn visual(levels: &[u8]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..levels.len()).collect();
    let (Some(&max), Some(low)) = (levels.iter().max(), levels.iter().filter(|l| *l % 2 == 1).min()) else { return order };
    for l in (*low..=max).rev() {
        let mut i = 0;
        while i < order.len() {
            if levels[order[i]] < l {
                i += 1;
                continue;
            }
            let end = (i..order.len()).find(|&k| levels[order[k]] < l).unwrap_or(order.len());
            order[i..end].reverse();
            i = end;
        }
    }
    order
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tekst w kolejności na ekranie. Wielkie litery udają hebrajskie, a `<`, `>` i `|` to RLI, LRI i PDI.
    fn shown(s: &str, base: Option<u8>) -> String {
        let map = |c: char| match c {
            'A'..='Z' => char::from_u32('א' as u32 + (c as u32 - 'A' as u32)).unwrap(),
            '<' => '\u{2067}',
            '>' => '\u{2066}',
            '|' => '\u{2069}',
            c => c,
        };
        let chars: Vec<char> = s.chars().collect();
        let text: String = s.chars().map(map).collect();
        visual(&levels(&text, base)).into_iter().map(|i| chars[i]).filter(|c| !matches!(c, '<' | '>' | '|')).collect()
    }

    #[test]
    fn kolejnosc_na_ekranie() {
        assert_eq!(shown("abc ABC def", None), "abc CBA def");
        assert_eq!(shown("ABC abc DEF", None), "FED abc CBA");
        assert_eq!(shown("ABC 123 DEF", Some(1)), "FED 123 CBA");
        assert_eq!(shown("ab (AB) cd", Some(0)), "ab (BA) cd");
        // Nawiasy odwracają się dopiero przy rysowaniu.
        assert_eq!(shown("A (b) C", Some(1)), "C )b( A");
        // Bez izolacji cyfra przechodzi na drugą stronę nazwy.
        assert_eq!(shown("ABC: 3 posts", Some(0)), "3 :CBA posts");
        assert_eq!(shown("<ABC|: 3 posts", Some(0)), "CBA: 3 posts");
        assert_eq!(shown("price 10$ ABC 20%", Some(0)), "price 10$ 20% CBA");
    }

    #[test]
    fn zwykly_tekst_jest_pomijany() {
        assert!(!needed("Zażółć gęślą jaźń – 123 €"));
        assert!(needed("abc א"));
    }

    #[test]
    fn kawalki() {
        assert_eq!(pieces("foo.", true), [(".", true), ("foo", false)]);
        assert_eq!(pieces("a \u{5D0}\u{5D1}", false), [("a ", false), ("\u{5D0}\u{5D1}", true)]);
        assert!(pieces("", true).is_empty());
    }
}
