//! Dopiski przy tekście: ruby (czytanie nad znakami) i znaki wyróżnienia z `text-emphasis`.
//!
//! Oba mieszczą się w odstępie między wierszami, a gdy brakuje w nim miejsca, podnoszą wiersz.

use crate::{
    block::Layout,
    inline::{Frag, Line, spec},
    tree::{Id, Kind},
};
use rf_css::{
    Style,
    style::{Emphasis, EmphasisShape, WritingMode},
};
use rf_text::{Fonts, Run, Spec};
use swash::text::{Category, Codepoint};

/// Złożony znak wyróżnienia, ten sam dla całego elementu.
pub struct Emphasized {
    pub runs: Vec<Run>,
    pub size: f32,
    pub width: f32,
    /// Ramka em znaku nad i pod jego linią bazową.
    pub em: (f32, f32),
    /// Czy znaki stoją nad tekstem, a w kolumnie po stronie górnych krawędzi liter.
    pub over: bool,
}

impl Emphasized {
    pub fn new(fonts: &Fonts, s: &Style) -> Option<Self> {
        let upright = matches!(s.writing_mode, WritingMode::VerticalRl | WritingMode::VerticalLr);
        let text = match &s.rare.emphasis {
            Emphasis::None => return None,
            Emphasis::Text(t) => t,
            Emphasis::Shape { open, shape } => match (shape.unwrap_or(if upright { EmphasisShape::Sesame } else { EmphasisShape::Circle }), open) {
                (EmphasisShape::Dot, false) => "•",
                (EmphasisShape::Dot, true) => "◦",
                (EmphasisShape::Circle, false) => "●",
                (EmphasisShape::Circle, true) => "○",
                (EmphasisShape::DoubleCircle, false) => "◉",
                (EmphasisShape::DoubleCircle, true) => "◎",
                (EmphasisShape::Triangle, false) => "▲",
                (EmphasisShape::Triangle, true) => "△",
                (EmphasisShape::Sesame, false) => "﹅",
                (EmphasisShape::Sesame, true) => "﹆",
            },
        };
        let spec = Spec { size: s.font_size / 2.0, ..spec(s) };
        let runs = fonts.shape(text, &spec);
        let em = fonts.em_box(&spec);
        Some(Emphasized {
            size: spec.size,
            width: runs.iter().flat_map(|r| &r.glyphs).map(|g| g.advance).sum(),
            em,
            over: Self::over(s),
            runs,
        })
    }

    fn over(s: &Style) -> bool {
        // W chińskim znaki stoją pod tekstem.
        let chinese = || s.locale.as_deref().and_then(|l| l.get(..2)).is_some_and(|l| l.eq_ignore_ascii_case("zh"));
        let (under, left) = s.rare.emphasis_position.unwrap_or_else(|| (chinese(), false));
        match s.writing_mode {
            WritingMode::Horizontal => !under,
            WritingMode::SidewaysLr => left,
            _ => !left,
        }
    }

    /// Miejsce na znaki po stronie mniejszych i większych współrzędnych.
    fn room(s: &Style) -> (f32, f32) {
        let tall = if s.rare.emphasis == Emphasis::None { 0.0 } else { s.font_size / 2.0 };
        if Self::over(s) != (s.writing_mode == WritingMode::VerticalLr) { (tall, 0.0) } else { (0.0, tall) }
    }

    /// Czy znak `c` dostaje wyróżnienie. Odstępy i interpunkcja go nie mają.
    pub fn covers(c: char) -> bool {
        use Category::*;
        // Te znaki Unicode zalicza do interpunkcji, ale czyta się je jak słowa.
        const WORDS: &str = "#%&@§¶‰‱٪؉؊⁊⁋⁓〽﹟﹠﹪﹫＃％＆＠";
        !matches!(
            c.category(),
            Other | Control | Format | Unassigned | Punctuation | ConnectorPunctuation | DashPunctuation | ClosePunctuation | FinalPunctuation
                | InitialPunctuation | OtherPunctuation | OpenPunctuation | Separator | LineSeparator | ParagraphSeparator | SpaceSeparator
        ) || WORDS.contains(c)
    }
}

impl Layout<'_> {
    /// Układa parę „podstawa i dopisek”. Wysokość pary to wiersz podstawy, a dopisek wystaje w interlinię.
    pub(crate) fn layout_ruby(&mut self, id: Id, width: f32) -> f32 {
        let &[base, note] = self.tree.boxes[id].children.as_slice() else { return 0.0 };
        self.tree.noted.insert(base, (0.0, false));
        for c in [base, note] {
            self.set_edges(c, width);
            let room = width - self.tree.boxes[c].margin.h();
            self.layout_forced(c, width, None, room.max(0.0), None);
        }
        let boxes = &self.tree.boxes;
        // W `vertical-lr` górne krawędzie liter są po stronie większych współrzędnych.
        let (under, flipped) = (boxes[id].style.rare.ruby_under, boxes[id].style.writing_mode == WritingMode::VerticalLr);
        let own = self.em_box(&boxes[id].style);
        let (top, bottom) = boxes[base].lines.first().map_or((0.0, own.0 + own.1), |l| self.inked(l, own, false));
        // Ramki em podstawy i dopisku stykają się.
        let n = &boxes[note];
        let own = self.em_box(&n.style);
        let first = n.lines.first().map_or((0.0, own.0 + own.1), |l| self.inked(l, own, false));
        let y = if under == flipped { top - first.1 } else { bottom - first.0 };
        let (h, left, tall) = (boxes[base].h, n.margin.left, own.0 + own.1);
        let n = &mut self.tree.boxes[note];
        (n.x, n.y) = (left, y);
        self.tree.noted.insert(base, (tall, under));
        h
    }

    /// Ramka em stylu względem linii bazowej: część po stronie mniejszych i większych współrzędnych.
    fn em_box(&self, s: &Style) -> (f32, f32) {
        let (up, down) = self.fonts.em_box(&spec(s));
        if s.writing_mode == WritingMode::VerticalLr { (down, up) } else { (up, down) }
    }

    /// Dopisek szerszy od podstawy może zajść na tekst obok, ale najwyżej na pół swojej litery.
    /// `beside` mówi, czy z lewej i z prawej stoi tekst.
    pub(crate) fn overhang(&mut self, id: Id, beside: (bool, bool)) {
        let &[base, note] = self.tree.boxes[id].children.as_slice() else { return };
        let spare = (self.tree.boxes[id].w - self.intrinsic(base).1) / 2.0;
        let over = spare.min(self.tree.boxes[note].style.font_size / 2.0).max(0.0);
        let margin = &mut self.tree.boxes[id].margin;
        (margin.left, margin.right) = (if beside.0 { -over } else { 0.0 }, if beside.1 { -over } else { 0.0 });
    }

    /// Skąd dokąd sięgają w wierszu ramki em tekstu, obrazy i dopiski. `own` to ramka tekstu samego kontenera,
    /// a `marks` mówi, czy liczyć znaki wyróżnienia.
    fn inked(&self, line: &Line, own: (f32, f32), marks: bool) -> (f32, f32) {
        let boxes = &self.tree.boxes;
        let at = line.y + line.base;
        let (mut top, mut bottom) = (at - own.0, at + own.1);
        for f in &line.frags {
            let (from, to) = match f {
                Frag::Text { owner, y, .. } => {
                    let s = &boxes[*owner].style;
                    let (em, (low, high)) = (self.em_box(s), if marks { Emphasized::room(s) } else { (0.0, 0.0) });
                    (y - em.0 - low, y + em.1 + high)
                }
                Frag::Box { .. } => continue,
                Frag::Atomic(a) => {
                    let b = &boxes[*a];
                    match (&b.kind, b.children.as_slice()) {
                        (Kind::Ruby, &[base, note]) => {
                            let part = |c: Id| {
                                let c = &boxes[c];
                                let own = self.em_box(&c.style);
                                c.lines.first().map_or((b.y, b.y), |l| {
                                    let (from, to) = self.inked(l, own, false);
                                    (b.y + c.y + from, b.y + c.y + to)
                                })
                            };
                            let (x, y) = (part(base), part(note));
                            // Znaki wyróżnienia przy podstawie stoją za dopiskiem.
                            let (low, high) = if marks { Emphasized::room(&b.style) } else { (0.0, 0.0) };
                            (x.0.min(y.0 - low), x.1.max(y.1 + high))
                        }
                        _ => (b.y, b.y + b.h),
                    }
                }
            };
            (top, bottom) = (top.min(from), bottom.max(to));
        }
        (top, bottom)
    }

    /// O ile odsunąć wiersz od poprzedniego, żeby zmieściły się dopiski. `room` to wolne miejsce pod poprzednim wierszem,
    /// ujemne, gdy jego dopiski wystają w dół. Zostaje w nim takie miejsce dla następnego wiersza.
    pub(crate) fn make_room(&self, line: &Line, own: &Style, room: &mut f32) -> f32 {
        let (top, bottom) = self.inked(line, self.em_box(own), true);
        // Sam tekst wyższy od wiersza nie rozpycha wierszy, tak jak bez dopisków.
        let em = self.em_box(own);
        let at = line.y + line.base;
        let top = if top < at - em.0 { top } else { top.max(line.y) };
        let bottom = if bottom > at + em.1 { bottom } else { bottom.min(line.y + line.h) };
        // Brak miejsca z obu stron się sumuje, a wolne miejsce jednej przydaje się drugiej.
        let push = line.y - top - *room;
        *room = line.y + line.h - bottom;
        push.max(0.0)
    }
}
