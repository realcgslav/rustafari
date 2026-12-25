//! `text-box-trim`: pierwszy i ostatni wiersz bez odstępu między tekstem a krawędzią pudełka.
//!
//! Pierwszy wiersz przycina się w chwili powstania, bo od niego zależy położenie następnych. Ostatni znamy dopiero
//! na końcu, więc wysokość tracą wtedy wszystkie pudełka, które się na nim kończą.

use crate::{
    block::Layout,
    inline::{Line, spec},
    tree::{Id, Kind},
};
use rf_css::{
    Style,
    style::{Display, Size, TextEdge, TextTrim, WritingMode},
};
use rf_text::Metrics;

impl Layout<'_> {
    /// Czy pudełko przycina swój pierwszy i ostatni wiersz.
    pub(crate) fn trims(&self, id: Id) -> (bool, bool) {
        let b = &self.tree.boxes[id];
        let t = b.style.rare.text_trim;
        let applies = t != TextTrim::None && matches!(b.kind, Kind::Block | Kind::Lines | Kind::Cell { .. });
        (applies && t != TextTrim::End, applies && t != TextTrim::Start)
    }

    /// Odległość wybranych linii pisma nad i pod linią bazową.
    fn letter_edges(&self, s: &Style, m: &Metrics) -> (f32, f32) {
        let (over, under) = s.rare.text_edge.unwrap_or((TextEdge::Text, TextEdge::Text));
        let em = self.fonts.em_box(&spec(s));
        let up = match over {
            TextEdge::Cap if m.cap_height > 0.0 => m.cap_height,
            TextEdge::Ex => m.x_height,
            TextEdge::Ideographic | TextEdge::Ink => em.0.round(),
            _ => m.ascent.round(),
        };
        let down = match under {
            TextEdge::Alphabetic => 0.0,
            TextEdge::Ideographic | TextEdge::Ink => em.1.round(),
            _ => m.descent.round(),
        };
        (up, down)
    }

    /// Wysokość tła elementu śródliniowego nad i pod linią bazową. `flipped` to wiersze, których początek leży pod tekstem.
    pub(crate) fn text_edges(&self, s: &Style, m: &Metrics, flipped: bool) -> (f32, f32) {
        let t = s.rare.text_trim;
        if t == TextTrim::None || s.display != Display::Inline {
            return (m.ascent, m.descent);
        }
        let (up, down) = self.letter_edges(s, m);
        let (start, end) = (t != TextTrim::End, t != TextTrim::Start);
        let (over, under) = if flipped { (end, start) } else { (start, end) };
        (if over { up } else { m.ascent }, if under { down } else { m.descent })
    }

    /// Linie pisma pudełka z wierszami od strony początku i końca.
    fn line_edges(&self, s: &Style) -> (f32, f32) {
        let (up, down) = self.letter_edges(s, &self.fonts.metrics(&spec(s)));
        if s.writing_mode == WritingMode::VerticalLr { (down, up) } else { (up, down) }
    }

    /// Odstęp między górą wiersza a tekstem.
    pub(crate) fn room_over(&self, s: &Style, line: &Line) -> f32 {
        line.base - self.line_edges(s).0
    }

    /// Same białe znaki między blokami. Element śródliniowy bez tekstu już się do nich nie zalicza.
    pub(crate) fn blank(&self, id: Id) -> bool {
        let b = &self.tree.boxes[id];
        b.node.is_none() && b.lines.is_empty() && b.h == 0.0 && !b.children.iter().any(|&c| self.tree.boxes[c].kind == Kind::Inline)
    }

    /// Przycina ostatni wiersz pudełka. Zwraca, o ile zmalała wysokość jego treści.
    pub(crate) fn trim_end(&mut self, id: Id) -> f32 {
        self.tree.boxes[id].key = 0;
        self.forget_struts(id);
        let b = &self.tree.boxes[id];
        if let Some(l) = b.lines.last() {
            let less = l.h - l.base - self.line_edges(&b.style).1;
            let end = l.y + l.h - less;
            self.tree.boxes[id].lines.last_mut().unwrap().h -= less;
            // `<br>`, który omija elementy pływające, trzyma dół treści.
            let floor = if self.broken.0 == id { self.broken.1 } else { f32::MIN };
            return end + less - end.max(floor.min(end + less));
        }
        let flow = b.children.iter().rev().copied().filter(|&c| !self.tree.is_out_of_flow(c) && !self.tree.is_float(c) && !self.tree.boxes[c].clamped);
        // Pusty blok zatrzymuje przycinanie, ale nie robią tego same białe znaki między blokami.
        let Some(c) = flow.skip_while(|&c| self.blank(c)).next() else { return 0.0 };
        let b = &self.tree.boxes[c];
        if !matches!(b.kind, Kind::Block | Kind::Lines) || self.is_columns(c) || b.border.bottom + b.padding.bottom > 0.0 {
            return 0.0;
        }
        let less = self.trim_end(c);
        let b = &self.tree.boxes[c];
        if less == 0.0 || b.style.height != Size::Auto {
            return 0.0;
        }
        let h = self.limit_height(c, b.h - less, None, Some(b.h - less));
        let less = b.h - h;
        self.tree.boxes[c].h = h;
        less
    }
}
