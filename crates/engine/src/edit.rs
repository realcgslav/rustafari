//! Edycja tekstu: jedna dla paska adresu i wszystkich pól na stronach.

use std::ops::Range;

#[derive(Default)]
pub struct Edit {
    text: String,
    /// Położenie kursora i drugiego końca zaznaczenia w bajtach.
    caret: usize,
    anchor: usize,
    lines: bool,
    /// Największa liczba znaków z atrybutu `maxlength`.
    max: Option<usize>,
    undo: Vec<(String, usize)>,
    redo: Vec<(String, usize)>,
    /// Czy ostatnia zmiana była dopisaniem znaku, więc kolejna należy do tego samego kroku cofania.
    typing: bool,
    /// Kolumna, w której kursor trzyma się podczas chodzenia w górę i w dół.
    pub column: Option<f32>,
}

/// Kierunek i skok ruchu kursora.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Step {
    Left,
    Right,
    WordLeft,
    WordRight,
    LineStart,
    LineEnd,
    Start,
    End,
}

/// Granice słowa, w którym leży bajt `at`. Odstępy i znaki przestankowe tworzą własne grupy.
pub fn word_at(text: &str, at: usize) -> Range<usize> {
    let class = |c: char| if c.is_alphanumeric() || c == '_' { 0 } else if c.is_whitespace() { 1 } else { 2 };
    let Some(c) = text[at..].chars().next().or_else(|| text.chars().next_back()) else { return 0..0 };
    let at = if at == text.len() { at - c.len_utf8() } else { at };
    let same = |d: &(usize, char)| class(d.1) == class(c);
    let start = text[..at].char_indices().rev().take_while(same).last().map_or(at, |d| d.0);
    let end = text[at..].char_indices().take_while(same).last().map_or(at, |d| at + d.0 + d.1.len_utf8());
    start..end
}

impl Edit {
    pub fn new(text: String, lines: bool, max: Option<usize>) -> Edit {
        let end = text.len();
        Edit { text, caret: end, anchor: end, lines, max, ..Edit::default() }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn caret(&self) -> usize {
        self.caret
    }

    /// The end of the selection that stays in place.
    pub fn anchor(&self) -> usize {
        self.anchor
    }

    pub fn range(&self) -> Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }

    pub fn selected(&self) -> &str {
        &self.text[self.range()]
    }

    pub fn select(&mut self, r: Range<usize>) {
        (self.anchor, self.caret, self.column, self.typing) = (r.start, r.end, None, false);
    }

    pub fn select_all(&mut self) {
        self.select(0..self.text.len());
    }

    /// Przenosi kursor. `extend` rozciąga zaznaczenie zamiast je porzucać.
    pub fn go(&mut self, at: usize, extend: bool) {
        // Miejsce wskazane w środku znaku cofamy na jego początek.
        self.caret = (0..=at.min(self.text.len())).rev().find(|&i| self.text.is_char_boundary(i)).unwrap_or(0);
        if !extend {
            self.anchor = self.caret;
        }
        self.typing = false;
    }

    fn target(&self, step: Step) -> usize {
        let (before, after) = self.text.split_at(self.caret);
        match step {
            Step::Left => before.char_indices().next_back().map_or(0, |c| c.0),
            Step::Right => self.caret + after.chars().next().map_or(0, char::len_utf8),
            Step::WordLeft => before.trim_end().char_indices().next_back().map_or(0, |c| word_at(before, c.0).start),
            Step::WordRight => {
                let end = word_at(&self.text, self.caret).end.max(self.caret);
                self.text.len() - self.text[end..].trim_start().len()
            }
            Step::LineStart => before.rfind('\n').map_or(0, |i| i + 1),
            Step::LineEnd => after.find('\n').map_or(self.text.len(), |i| self.caret + i),
            Step::Start => 0,
            Step::End => self.text.len(),
        }
    }

    pub fn step(&mut self, step: Step, extend: bool) {
        let r = self.range();
        // Strzałka bez Shift porzuca zaznaczenie i zostaje na jego brzegu.
        let at = match step {
            Step::Left if !extend && !r.is_empty() => r.start,
            Step::Right if !extend && !r.is_empty() => r.end,
            s => self.target(s),
        };
        self.go(at, extend);
        self.column = None;
    }

    fn remember(&mut self, typing: bool) {
        if !(typing && self.typing) {
            self.undo.push((self.text.clone(), self.caret));
            if self.undo.len() > 100 {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
    }

    /// Wstawia tekst w miejsce zaznaczenia. Zwraca, czy coś się zmieniło.
    pub fn insert(&mut self, s: &str) -> bool {
        let r = self.range();
        let s = s.replace("\r\n", "\n").replace('\r', "\n");
        let clean = s.chars().filter(|&c| !c.is_control() || self.lines && matches!(c, '\n' | '\t'));
        let kept = self.text.chars().count() - self.selected().chars().count();
        let s: String = clean.take(self.max.map_or(usize::MAX, |m| m.saturating_sub(kept))).collect();
        if s.is_empty() && r.is_empty() {
            return false;
        }
        let typing = r.is_empty() && s.chars().count() == 1 && s != " ";
        self.remember(typing);
        self.text.replace_range(r.clone(), &s);
        self.go(r.start + s.len(), false);
        (self.typing, self.column) = (typing, None);
        true
    }

    /// Usuwa zaznaczenie, a gdy go nie ma, tekst do miejsca wskazanego przez `step`.
    pub fn delete(&mut self, step: Step) -> bool {
        let r = if self.range().is_empty() { self.caret.min(self.target(step))..self.caret.max(self.target(step)) } else { self.range() };
        if r.is_empty() {
            return false;
        }
        self.remember(false);
        self.text.replace_range(r.clone(), "");
        self.go(r.start, false);
        self.column = None;
        true
    }

    pub fn undo(&mut self, redo: bool) -> bool {
        let (from, to) = if redo { (&mut self.redo, &mut self.undo) } else { (&mut self.undo, &mut self.redo) };
        let Some((text, caret)) = from.pop() else { return false };
        to.push((std::mem::replace(&mut self.text, text), self.caret));
        self.go(caret, false);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pisanie_i_ruch() {
        let mut e = Edit::new("ąb cd".into(), false, None);
        e.step(Step::WordLeft, false);
        assert_eq!(e.caret(), "ąb ".len());
        e.step(Step::WordLeft, true);
        assert_eq!(e.selected(), "ąb ");
        e.step(Step::Right, false);
        assert_eq!((e.caret(), e.selected()), ("ąb ".len(), ""));
        e.delete(Step::Left);
        e.delete(Step::Left);
        assert_eq!(e.text(), "ącd");
        e.step(Step::Start, false);
        e.step(Step::WordRight, true);
        e.insert("nowy\n\ttekst");
        assert_eq!((e.text(), e.caret()), ("nowytekst", 9));
        e.go(1, false);
        e.delete(Step::WordRight);
        assert_eq!(e.text(), "n");
    }

    #[test]
    fn cofanie_i_limity() {
        let mut e = Edit::new(String::new(), true, Some(4));
        for c in ["a", "b", "\n", "c", "d"] {
            e.insert(c);
        }
        assert_eq!(e.text(), "ab\nc");
        e.step(Step::LineStart, false);
        assert_eq!(e.caret(), 3);
        while e.undo(false) {}
        assert_eq!(e.text(), "");
        while e.undo(true) {}
        assert_eq!(e.text(), "ab\nc");
        e.select_all();
        e.insert("xyzuw");
        assert_eq!(e.text(), "xyzu");
    }

    #[test]
    fn slowa() {
        assert_eq!(word_at("ala ma, kota", 5), 4..6);
        assert_eq!(word_at("ala ma, kota", 6), 6..7);
        assert_eq!(word_at("kot", 3), 0..3);
        assert_eq!(word_at("", 0), 0..0);
    }
}
