//! Tekst w SVG. Glify zamieniamy na ścieżki, więc działają na nich gradienty, obrys i każde przekształcenie.

use crate::{Builder, Cx, DEPTH, number};
use rf_css::{
    Style,
    style::{Display, TextAnchor, WhiteSpace, decoration},
};
use rf_dom::{NodeData, NodeId};
use rf_layout::spec;
use rf_render::{IDENTITY, Node, Path, apply};
use rf_text::{Command, Run};
use std::rc::Rc;

/// Fragment tekstu jednego elementu, ułożony od `x`.
struct Piece {
    style: Rc<Style>,
    runs: Vec<Run>,
    x: f32,
    y: f32,
    width: f32,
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
    /// Spacja, która pojawi się tylko wtedy, gdy będzie po niej tekst.
    space: bool,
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
        self.space = false;
    }
}

/// Współrzędne kolejnych znaków z atrybutów `x`, `y`, `dx` i `dy`, od ostatniej.
type Lists = [Vec<f32>; 4];

impl Builder<'_> {
    pub(crate) fn text(&mut self, n: NodeId, style: &Rc<Style>, cx: &Cx, out: &mut Vec<Node>) {
        let mut pen = Pen::default();
        self.span(n, style, 0, cx, &mut pen);
        pen.finish();
        for p in pen.pieces {
            let mut path = Path::default();
            let y = p.y + p.style.rare.baseline * p.style.font_size;
            for r in &p.runs {
                for g in r.glyphs.iter().filter(|g| g.id != u16::MAX) {
                    outline(&self.fonts.outline(&r.face, g.id, p.style.font_size), (p.x + g.x, y + g.y), &mut path);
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
                self.paint(path, &p.style, cx, None, out);
            }
        }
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
                NodeData::Text(_) => self.characters(doc.text(c).unwrap_or_default(), keep, style, lines, &mut lists, pen),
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

    fn characters(&mut self, text: &str, keep: bool, style: &Rc<Style>, lines: u8, lists: &mut Lists, pen: &mut Pen) {
        let clean = if keep { text.replace(['\n', '\t', '\r'], " ") } else { text.split_ascii_whitespace().collect::<Vec<_>>().join(" ") };
        let blank = |c: Option<char>| !keep && c.is_some_and(|c| c.is_ascii_whitespace());
        pen.space |= blank(text.chars().next()) && !pen.pieces.is_empty();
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
            let spaced = if std::mem::take(&mut pen.space) { format!(" {now}") } else { now.to_owned() };
            self.piece(&spaced, style, lines, pen);
        }
        pen.space = blank(text.chars().last());
    }

    fn piece(&mut self, text: &str, style: &Rc<Style>, lines: u8, pen: &mut Pen) {
        self.budget = self.budget.saturating_sub(text.len());
        if self.budget == 0 {
            return;
        }
        let mut runs = self.fonts.shape(text, &spec(style));
        let (mut extra, mut width) = (0.0, 0.0);
        for g in runs.iter_mut().flat_map(|r| &mut r.glyphs) {
            g.x += extra;
            let word = text.as_bytes().get(g.cluster as usize) == Some(&b' ');
            extra += style.letter_spacing + if word { style.word_spacing } else { 0.0 };
            width += g.advance;
        }
        width += extra;
        pen.pieces.push(Piece { style: style.clone(), runs, x: pen.x, y: pen.y, width, lines });
        pen.x += width;
    }
}

/// Kontur glifu z osią y w górę dopisany do ścieżki.
fn outline(commands: &[Command], (x, y): (f32, f32), out: &mut Path) {
    let at = |p: rf_text::Vector| apply(&[1.0, 0.0, 0.0, -1.0, x, y], (p.x, p.y));
    for c in commands {
        match *c {
            Command::MoveTo(p) => out.move_to(at(p)),
            Command::LineTo(p) => out.line_to(at(p)),
            Command::QuadTo(c, p) => out.quad_to(at(c), at(p)),
            Command::CurveTo(a, b, p) => out.cubic_to(at(a), at(b), at(p)),
            Command::Close => out.close(),
        }
    }
}
