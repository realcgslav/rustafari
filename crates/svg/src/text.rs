//! Tekst w SVG. Glify zamieniamy na ścieżki, więc działają na nich gradienty, obrys i każde przekształcenie.

use crate::{Builder, Cx, DEPTH, Mode, number, paint::{half_stroke, white}};
use rf_css::{
    Style,
    style::{Display, Fill, TextAnchor, WhiteSpace, decoration},
};
use rf_dom::{NodeData, NodeId};
use rf_layout::spec;
use rf_render::{IDENTITY, Node, Path, Rect};
use rf_text::Run;
use std::rc::Rc;

/// Fragment tekstu jednego elementu, ułożony od `x`.
pub(crate) struct Piece {
    /// The element whose text it is.
    pub owner: NodeId,
    pub style: Rc<Style>,
    pub text: String,
    pub runs: Vec<Run>,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    /// Podkreślenia elementu i jego przodków.
    lines: u8,
}

#[derive(Default)]
struct Pen {
    x: f32,
    y: f32,
    pieces: Vec<Piece>,
    /// Pierwszy fragment ciągu, który `text-anchor` przesuwa razem.
    chunk: usize,
    anchor: Option<(TextAnchor, f32)>,
    /// A space that shows only when text comes after it, with the element it stands in.
    space: Option<(NodeId, Rc<Style>, u8)>,
}

impl Pen {
    /// Kończy ciąg i przesuwa go zgodnie z `text-anchor`.
    fn finish(&mut self) {
        if let Some((anchor, start)) = self.anchor.take() {
            let width = self.x - start;
            let shift = match anchor {
                TextAnchor::Start => 0.0,
                TextAnchor::Middle => -width / 2.0,
                TextAnchor::End => -width,
            };
            self.pieces[self.chunk..].iter_mut().for_each(|p| p.x += shift);
        }
        self.chunk = self.pieces.len();
        self.space = None;
    }
}

/// Współrzędne kolejnych znaków z atrybutów `x`, `y`, `dx` i `dy`, od ostatniej.
type Lists = [Vec<f32>; 4];

impl Builder<'_> {
    pub(crate) fn text(&mut self, n: NodeId, style: &Rc<Style>, cx: &Cx, out: &mut Vec<Node>) {
        let pieces = self.pieces(n, style, cx);
        if matches!(cx.mode, Mode::Measure | Mode::Outline) {
            // Text is measured by the cells of its letters and not by their ink.
            for p in &pieces {
                let r = self.cell(p).grow([if cx.mode == Mode::Outline { half_stroke(&p.style, cx) } else { 0.0 }; 4]);
                out.push(white(Path::rect(r.x0, r.y0, r.w(), r.h(), 0.0, 0.0), cx.matrix, false));
            }
            return;
        }
        // A gradient spans the whole text, also when only a part of it is filled with one.
        let inked = pieces.iter().any(|p| [&p.style.rare.fill, &p.style.rare.stroke].iter().any(|f| matches!(f, Fill::Url(..))));
        let area = pieces.iter().filter(|_| inked).map(|p| self.cell(p)).reduce(|a, b| a.or(&b));
        for p in pieces {
            let mut path = Path::default();
            let y = p.y + p.style.rare.baseline * p.style.font_size;
            for r in &p.runs {
                for g in r.glyphs.iter().filter(|g| g.id != u16::MAX) {
                    path.glyph(&self.fonts.outline(&r.face, g.id, p.style.font_size), (p.x + g.x, y + g.y));
                }
            }
            let m = self.fonts.metrics(&spec(&p.style));
            for (bit, dy) in [(decoration::UNDERLINE, -m.underline_offset), (decoration::OVERLINE, -m.ascent), (decoration::LINE_THROUGH, -m.x_height * 0.6)] {
                if p.lines & bit != 0 {
                    let t = m.underline_size.max(0.5);
                    path.extend(&Path::rect(p.x, y + dy - t / 2.0, p.width, t, 0.0, 0.0), &IDENTITY);
                }
            }
            self.budget = self.budget.saturating_sub(path.len());
            if !path.is_empty() {
                self.paint(path, &p.style, cx, None, area, out);
            }
        }
    }

    /// The text of `<text>` in the pieces it is laid out in.
    pub(crate) fn pieces(&mut self, n: NodeId, style: &Rc<Style>, cx: &Cx) -> Vec<Piece> {
        let mut pen = Pen::default();
        self.span(n, style, 0, cx, &mut pen);
        pen.finish();
        pen.pieces
    }

    /// The box of a piece: as wide as its text and as high as its font.
    pub(crate) fn cell(&self, p: &Piece) -> Rect {
        let m = self.fonts.metrics(&spec(&p.style));
        let (up, down) = (m.ascent.round(), m.descent.round());
        Rect::new(p.x, p.y + p.style.rare.baseline * p.style.font_size - up, p.width, up + down)
    }

    fn span(&mut self, n: NodeId, style: &Rc<Style>, lines: u8, cx: &Cx, pen: &mut Pen) {
        let list = |i: usize| -> Vec<f32> {
            let parts = self.attr(n, ["x", "y", "dx", "dy"][i]).unwrap_or_default().split([',', ' ', '\n', '\t']).filter(|p| !p.is_empty());
            let mut v: Vec<f32> = parts.map_while(|p| number::length(p, style.font_size, [cx.size.0, cx.size.1][i % 2])).collect();
            v.reverse();
            v
        };
        let mut lists: Lists = std::array::from_fn(list);
        let lines = lines | style.decoration_line;
        let keep = self.attr(n, "xml:space") == Some("preserve") || matches!(style.white_space, WhiteSpace::Pre | WhiteSpace::PreWrap | WhiteSpace::BreakSpaces);
        let doc = self.doc;
        for c in doc.children(n) {
            match doc.data(c) {
                NodeData::Text(_) => self.characters(n, doc.text(c).unwrap_or_default(), keep, style, lines, &mut lists, pen),
                NodeData::Element { .. } if matches!(doc.tag(c), Some("tspan" | "a" | "textPath")) && self.depth < DEPTH => {
                    self.depth += 1;
                    let s = self.style(c, style);
                    if s.display != Display::None {
                        self.span(c, &s, lines, cx, pen);
                    }
                    self.depth -= 1;
                }
                _ => {}
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn characters(&mut self, n: NodeId, text: &str, keep: bool, style: &Rc<Style>, lines: u8, lists: &mut Lists, pen: &mut Pen) {
        let clean = if keep { text.replace(['\n', '\t', '\r'], " ") } else { text.split_ascii_whitespace().collect::<Vec<_>>().join(" ") };
        let blank = |c: Option<char>| !keep && c.is_some_and(|c| c.is_ascii_whitespace());
        let space = || Some((n, style.clone(), lines));
        if blank(text.chars().next()) && !pen.pieces.is_empty() && pen.space.is_none() {
            pen.space = space();
        }
        let mut rest = clean.as_str();
        if rest.is_empty() {
            return;
        }
        while !rest.is_empty() {
            // Znaki z własnym położeniem składamy osobno, a resztę w całości.
            let single = lists.iter().any(|l| l.len() > 1);
            let end = if single { rest.chars().next().unwrap().len_utf8() } else { rest.len() };
            let (now, later) = rest.split_at(end);
            rest = later;
            let [x, y, dx, dy] = lists.each_mut().map(Vec::pop);
            if x.is_some() || y.is_some() {
                pen.finish();
                (pen.x, pen.y) = (x.unwrap_or(pen.x), y.unwrap_or(pen.y));
            }
            (pen.x, pen.y) = (pen.x + dx.unwrap_or(0.0), pen.y + dy.unwrap_or(0.0));
            pen.anchor.get_or_insert((style.rare.text_anchor, pen.x));
            let mut text = now.to_owned();
            match pen.space.take() {
                Some((owner, ..)) if owner == n => text.insert(0, ' '),
                Some((owner, style, lines)) => self.piece(owner, " ".into(), &style, lines, pen),
                None => {}
            }
            self.piece(n, text, style, lines, pen);
        }
        if blank(text.chars().last()) {
            pen.space = space();
        }
    }

    fn piece(&mut self, owner: NodeId, text: String, style: &Rc<Style>, lines: u8, pen: &mut Pen) {
        self.budget = self.budget.saturating_sub(text.len());
        if self.budget == 0 {
            return;
        }
        let mut runs = self.fonts.shape(&text, &spec(style));
        let (mut extra, mut width) = (0.0, 0.0);
        for g in runs.iter_mut().flat_map(|r| &mut r.glyphs) {
            g.x += extra;
            let word = text.as_bytes().get(g.cluster as usize) == Some(&b' ');
            extra += style.letter_gap() + if word { style.word_gap() } else { 0.0 };
            width += g.advance;
        }
        width += extra;
        pen.pieces.push(Piece { owner, style: style.clone(), text, runs, x: pen.x, y: pen.y, width, lines });
        pen.x += width;
    }
}
