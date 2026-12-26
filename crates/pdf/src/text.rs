//! The text of a page: letters scattered over the paper, put back into words and lines.

use crate::{
    links::words,
    order::{self, Cell, leftward, plain},
    wire::{Line, Look, Word},
};
use hayro_interpret::{
    BlendMode, ClipPath, Device, DrawMode, DrawProps, ImageDrawProps, SoftMask,
    font::{Glyph, GlyphRun},
    hayro_cmap::{BfString, WritingMode},
    hayro_syntax::object::{Dict, String as Text},
    kurbo::{Affine, BezPath, Point, Shape, Vec2},
};
use rf_text::broad;
use std::collections::HashMap;

/// More letters than that on one page nobody reads.
const LETTERS: usize = 400_000;
/// How far back a line looks for the rest of itself.
const BACK: usize = 60;

/// Collects the text and paints nothing.
#[derive(Default)]
pub struct Scribe {
    size: (f64, f64),
    rows: Vec<Row>,
    /// The row being written.
    open: Option<Row>,
    left: usize,
    /// How deep the marks in the file are nested.
    depth: usize,
    said: Option<Said>,
    /// The place of the pieces of the page in the order of reading, and the pieces that the text is in now, from the outside.
    order: HashMap<i32, u32>,
    pieces: Vec<(usize, u32)>,
    look: Look,
}

/// Shapes that stand for a text which the file gives in words.
struct Said {
    text: String,
    depth: usize,
    shapes: Vec<(String, Spot)>,
}

/// The place of a letter.
#[derive(Clone, Copy)]
struct Spot {
    at: Point,
    /// The direction in which the row runs, one point long.
    way: Vec2,
    /// From the baseline to the top, as long as the letters are large.
    up: Vec2,
    width: f64,
    /// Upright letters, one under the other.
    down: bool,
}

impl Spot {
    fn new(m: Affine, advance: f64) -> Option<Spot> {
        let at = m * Point::ZERO;
        let (along, up) = (m * Point::new(1.0, 0.0) - at, m * Point::new(0.0, 1000.0) - at);
        let fine = along.hypot() > 0.0 && (0.1..1e5).contains(&up.hypot());
        fine.then(|| Spot { at, way: along / along.hypot(), up, width: advance.max(0.0) * along.hypot(), down: false })
    }

    fn size(&self) -> f64 {
        self.up.hypot()
    }

    /// The same letter as a part of a column.
    fn turned(self) -> Spot {
        if self.down {
            return self;
        }
        Spot { at: self.at + self.way * (self.width / 2.0) + self.up * 0.88, way: -self.up / self.size(), width: self.size(), down: true, ..self }
    }
}

struct Row {
    spot: Spot,
    look: Look,
    /// Where on the row its letters stand, in the order in which they came.
    cells: Vec<Cell>,
    from: f64,
    to: f64,
    /// Where the last letter was written.
    last: Point,
    /// Has letters that are written from the right.
    left: bool,
    /// Runs leftward as a whole.
    rtl: bool,
    /// Its place in the order that the author gives.
    piece: Option<u32>,
}

/// Letters of East Asia, which can stand under one another.
fn square(text: &str) -> bool {
    text.chars().all(|c| broad(c) || matches!(c, '\u{AC00}'..='\u{D7FF}'))
}

impl Row {
    fn new(text: String, spot: Spot, look: Look) -> Row {
        let mut r = Row { spot, look, cells: vec![], from: 0.0, to: 0.0, last: spot.at, left: false, rtl: false, piece: None };
        r.write(text, 0.0, spot);
        r
    }

    fn write(&mut self, text: String, from: f64, spot: Spot) {
        let to = from + spot.width;
        (self.from, self.to) = (self.from.min(from), self.to.max(to));
        self.left |= leftward(&text);
        self.last = spot.at;
        self.cells.push(Cell { text, from, to });
    }

    /// How far a place is along the row, and how far off it.
    fn place(&self, s: &Spot) -> Option<(f64, f64)> {
        let old = self.spot.size();
        let alike = s.way.dot(self.spot.way) > 0.99 && (0.4..2.5).contains(&(s.size() / old));
        // Latin letters that lie in a column have their baseline left of its middle.
        let at = if self.spot.down && !s.down { s.at + s.up * 0.35 } else { s.at };
        let by = at - self.spot.at;
        alike.then(|| (by.dot(self.spot.way), by.cross(self.spot.way).abs()))
    }

    /// Takes the next letter, if it belongs here.
    fn take(&mut self, text: &str, spot: Spot) -> bool {
        let old = self.spot.size();
        let last = &self.cells[self.cells.len() - 1].text;
        if last == text && (spot.at - self.last).hypot() < old * 0.1 {
            // The same once more, to look bold.
            return true;
        }
        let mut spot = spot;
        if !text.is_ascii() && !spot.down && square(text) && square(last) {
            let (a, b) = (self.spot.turned(), spot.turned());
            let by = b.at - a.at;
            if self.spot.down {
                spot = b;
            } else if self.cells.len() == 1 && by.cross(a.way).abs() < 0.35 * old && (0.6..1.35).contains(&(by.dot(a.way) / old)) {
                let first = std::mem::take(&mut self.cells[0].text);
                *self = Row { piece: self.piece, ..Row::new(first, a, self.look) };
                spot = b;
            }
        }
        let Some((to, off)) = self.place(&spot) else { return false };
        let (gap, before) = (to - self.to, self.from - to - spot.width);
        // Words from the right may come in the order in which they are read.
        let near = (-0.8 * old..3.0 * old).contains(&gap) || (self.left || leftward(text)) && (to >= self.from && gap <= 0.0 || (-0.8 * old..old).contains(&before));
        if off >= old * 0.5 || !near {
            return false;
        }
        self.write(text.into(), to, spot);
        true
    }

    /// Takes another row that is a part of this one.
    fn join(&mut self, r: Row) -> Option<Row> {
        let old = self.spot.size();
        let place = if self.spot.down && !r.spot.down && r.cells.iter().all(|c| square(&c.text)) { self.place(&r.spot.turned()) } else { self.place(&r.spot) };
        let near = |(at, off): (f64, f64)| off < old * 0.5 && at + r.from < self.to + old && at + r.to > self.from - old;
        let Some((at, _)) = place.filter(|p| (self.left || r.left || self.spot.down) && near(*p)) else { return Some(r) };
        (self.from, self.to) = (self.from.min(at + r.from), self.to.max(at + r.to));
        self.left |= r.left;
        self.cells.extend(r.cells.into_iter().map(|c| Cell { from: at + c.from, to: at + c.to, ..c }));
        None
    }

    /// The line in the order of reading, from cells that are in that order.
    fn line(&self, cells: Vec<(Cell, bool)>, rtl: bool) -> Line {
        let (size, spot) = (self.spot.size(), &self.spot);
        // In a row with words from the right, the places count along the text and not along the paper.
        let along = self.left;
        let mut words: Vec<Word> = vec![];
        let (mut pen, mut end) = (0.0, self.from);
        for (c, _) in cells {
            let count = c.text.chars().count().max(1) as f64;
            let step = (c.to - c.from) / count;
            // Several spaces in a row are only wide, and no line starts with one.
            let spaced = |words: &[Word]| words.last().is_none_or(|w| w.text.ends_with(' '));
            if !along && c.from - end > 0.12 * size && !c.blank() && !spaced(&words) {
                words.last_mut().unwrap().text.push(' ');
            }
            for (i, l) in c.text.chars().enumerate() {
                match (l.is_whitespace(), spaced(&words)) {
                    (true, true) => {}
                    (false, true) => {
                        let at = i as f64 * step + if along { pen } else { c.from - self.from };
                        words.push(Word { text: l.into(), at: at as f32 });
                    }
                    (blank, false) => words.last_mut().unwrap().text.push(if blank { ' ' } else { l }),
                }
            }
            pen += c.to - c.from;
            end = f64::max(end, c.to);
        }
        if let Some(w) = words.last_mut() {
            w.text.truncate(w.text.trim_end().len());
        }
        let at = spot.at + spot.way * self.from;
        Line { at: (at.x as f32, at.y as f32), way: (spot.way.x as f32, spot.way.y as f32), size: size as f32, width: (self.to - self.from) as f32, look: self.look, rtl, down: spot.down, words }
    }
}

impl Scribe {
    pub fn new(size: (f32, f32), order: HashMap<i32, u32>) -> Scribe {
        Scribe { order, size: (size.0 as f64, size.1 as f64), left: LETTERS, ..Scribe::default() }
    }

    pub fn finish(mut self) -> Vec<Line> {
        self.close();
        // Whether the last row that says so ran leftward: one with a word of both may be either.
        let mut last = false;
        let mut turned = vec![];
        let mut rows = std::mem::take(&mut self.rows);
        // What the author gives no place stays behind the row that it followed.
        let mut place = 0;
        for r in &mut rows {
            place = r.piece.unwrap_or(place);
            r.piece = Some(place);
        }
        rows.sort_by_key(|r| r.piece);
        for r in &mut rows {
            let mut cells = std::mem::take(&mut r.cells);
            if !r.left {
                if r.spot.down {
                    cells = order::sorted(cells, r.spot.size());
                }
                turned.push(cells.into_iter().map(|c| (c, false)).collect());
                continue;
            }
            let mut cells = order::on_paper(cells, r.spot.size());
            // Every cell takes the paper up to the next one.
            for i in 1..cells.len() {
                cells[i - 1].to = cells[i].from;
            }
            let count = |left: bool| cells.iter().flat_map(|c| c.text.chars()).filter(|c| c.is_alphabetic() && leftward(c.encode_utf8(&mut [0; 4])) == left).count();
            let (right, left) = (count(false), count(true));
            last = if right * 2 < left || left * 2 < right { left > right } else { last };
            r.rtl = last;
            turned.push(order::logical(cells, last));
        }
        if rows.iter().any(|r| r.left) {
            order::brackets(&mut turned);
        }
        let mut lines: Vec<Line> = vec![];
        for (r, cells) in rows.iter().zip(turned) {
            let line = r.line(cells, r.rtl);
            // Some programs make letters bold by writing the line twice.
            let near = |l: &Line| (l.at.0 - line.at.0).hypot(l.at.1 - line.at.1) < line.size * 0.15;
            if !line.words.is_empty() && !lines.last().is_some_and(|l| near(l) && l.words.iter().map(|w| &w.text).eq(line.words.iter().map(|w| &w.text))) {
                lines.push(line);
            }
        }
        order::syllables(&mut lines);
        lines
    }

    fn close(&mut self) {
        let mut row = self.open.take();
        for r in self.rows.iter_mut().rev().take(BACK) {
            let Some(now) = row else { return };
            row = r.join(now);
        }
        self.rows.extend(row);
    }

    fn letter(&mut self, text: String, spot: Spot, look: Look) {
        let inside = (0.0..=self.size.0).contains(&spot.at.x) && (0.0..=self.size.1).contains(&spot.at.y);
        if text.is_empty() || !inside || self.left == 0 {
            return;
        }
        self.left -= 1;
        if self.open.as_mut().is_some_and(|o| o.take(&text, spot)) {
            return;
        }
        self.close();
        // No line starts with a space.
        if !text.trim().is_empty() {
            self.open = Some(Row { piece: self.pieces.last().map(|p| p.1), ..Row::new(text, spot, look) });
        }
    }

    /// Writes what the file says instead of the shapes, over all the paper they take.
    fn say(&mut self, said: Said, look: Look) {
        let Some(&(_, base)) = said.shapes.iter().max_by(|a, b| a.1.width.total_cmp(&b.1.width)) else { return };
        let by = |s: &Spot| ((s.at - base.at).dot(base.way), (s.at - base.at).cross(base.way).abs());
        let read: String = said.shapes.iter().flat_map(|s| s.0.chars()).filter(|c| !c.is_whitespace()).collect();
        let one = said.shapes.iter().all(|(_, s)| by(s).1 < base.size() && s.way.dot(base.way) > 0.99);
        // Where the shapes say the same or lie on several lines, each has its own place.
        if read.chars().eq(said.text.chars().filter(|c| !c.is_whitespace())) || !one && !read.is_empty() {
            said.shapes.into_iter().for_each(|(t, s)| self.letter(t, s, look));
            return;
        }
        // A hint where a word may be split, with a hyphen only if the split is there.
        let text = if said.text == "\u{AD}" { if read.is_empty() { String::new() } else { "-".into() } } else { said.text };
        let from = said.shapes.iter().map(|(_, s)| by(s).0).fold(0.0, f64::min);
        let to = said.shapes.iter().map(|(_, s)| by(s).0 + s.width).fold(base.width, f64::max);
        self.letter(text, Spot { at: base.at + base.way * from, width: to - from, ..base }, look);
    }
}

/// No-break spaces are spaces and joined letters are letters to whoever searches or copies.
fn readable(text: &str) -> String {
    if text.bytes().all(|b| (b' '..=b'~').contains(&b)) {
        return text.into();
    }
    text.chars().filter(|c| c.is_whitespace() || !c.is_control()).map(|c| if c.is_whitespace() { " ".into() } else { plain(c) }).collect()
}

impl<'a> Device<'a> for Scribe {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode, _: bool, _: bool) {}
    fn draw_image(&mut self, _: hayro_interpret::Image<'a, '_>, _: ImageDrawProps<'a>) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}

    /// Text nobody can see counts too: that is how scanned pages carry what was read from them.
    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, _: &DrawMode) {
        let font = run.glyphs().iter().find_map(|g| if let Glyph::Outline(o) = &**g { o.font_data() } else { None });
        let look = font.map_or(Look::default(), |f| Look { serif: f.is_serif, mono: f.is_monospace, bold: f.weight.is_some_and(|w| w >= 600), italic: f.is_italic });
        for g in run.glyphs() {
            let text = match g.as_unicode() {
                Some(BfString::Char(c)) => readable(c.encode_utf8(&mut [0; 4])),
                Some(BfString::String(s)) => readable(&s),
                None => String::new(),
            };
            let advance = match &**g {
                Glyph::Outline(o) => o.advance_width(),
                Glyph::Type3(t) => t.advance_width(),
            };
            let m = props.transform * g.transform();
            let Some(mut spot) = Spot::new(m, advance.unwrap_or(0.0) as f64) else { continue };
            // A sign over a letter from the right has no width, and its ink says where it belongs.
            if spot.width < 0.05 * spot.size()
                && text.chars().any(|c| ('\u{591}'..'\u{8FF}').contains(&c))
                && let Glyph::Outline(o) = &**g
            {
                spot.at += spot.way * (m * o.outline().bounding_box().center() - spot.at).dot(spot.way);
            }
            if run.writing_mode() == WritingMode::Vertical {
                spot = spot.turned();
            }
            match &mut self.said {
                Some(s) if s.shapes.len() < LETTERS => s.shapes.push((text, spot)),
                Some(_) => {}
                None => self.letter(text, spot, look),
            }
            self.look = look;
        }
    }

    fn begin_marked_content(&mut self, _: &[u8], properties: Option<&Dict<'_>>) {
        self.depth += 1;
        if let Some(&place) = properties.and_then(|p| self.order.get(&p.get::<i32>("MCID")?)) {
            self.pieces.push((self.depth, place));
        }
        if self.said.is_none() && let Some(text) = properties.and_then(|p| p.get::<Text>("ActualText")) {
            self.said = Some(Said { text: readable(&words(text.as_bytes())), depth: self.depth, shapes: vec![] });
        }
    }

    fn end_marked_content(&mut self) {
        if let Some(said) = self.said.take_if(|s| s.depth == self.depth) {
            self.say(said, self.look);
        }
        self.pieces.pop_if(|p| p.0 == self.depth);
        self.depth = self.depth.saturating_sub(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(letters: &[(&str, f64, f64)]) -> Vec<String> {
        let mut s = Scribe::new((600.0, 800.0), HashMap::new());
        // Letters of 10 points, each half as wide.
        letters.iter().for_each(|(t, x, y)| s.letter(t.to_string(), Spot::new(Affine::new([0.01, 0.0, 0.0, -0.01, *x, *y]), 500.0).unwrap(), Look::default()));
        s.finish().iter().map(|l| l.words.iter().map(|w| &*w.text).collect()).collect()
    }

    #[test]
    fn letters_become_lines() {
        assert_eq!(lines(&[("ż", 10.0, 50.0), ("ó", 15.0, 50.0), ("ł", 24.0, 50.0), ("w", 29.0, 50.0)]), ["żó łw"]);
        // A new line, a far column, and an index above the line.
        assert_eq!(lines(&[("a", 10.0, 50.0), ("b", 10.0, 62.0), ("c", 100.0, 62.0), ("2", 105.0, 58.0)]), ["a", "b", "c2"]);
        // Letters and lines that are there twice to look bold.
        assert_eq!(lines(&[("a", 10.0, 50.0), ("a", 10.3, 50.0), ("a", 15.0, 50.0)]), ["aa"]);
        assert_eq!(lines(&[("a", 10.0, 50.0), ("b", 15.0, 50.0), ("a", 10.5, 50.0), ("b", 15.5, 50.0)]), ["ab"]);
        assert_eq!(lines(&[(" ", 10.0, 50.0), ("a", 15.0, 50.0), (" ", 20.0, 50.0), (" ", 25.0, 50.0), ("b", 30.0, 50.0), ("x", 700.0, 50.0)]), ["a b"]);
    }

    #[test]
    fn words_from_the_right() {
        // Backwards as on paper, and in the order of reading with a number that runs the other way.
        assert_eq!(lines(&[("ג", 10.0, 50.0), ("ב", 15.0, 50.0), ("א", 20.0, 50.0)]), ["אבג"]);
        assert_eq!(lines(&[("א", 60.0, 50.0), ("ב", 55.0, 50.0), (" ", 50.0, 50.0), ("4", 40.0, 50.0), ("5", 45.0, 50.0), ("ג", 30.0, 50.0)]), ["אב 45 ג"]);
        // A number far wider than a letter.
        let long: Vec<(&str, f64, f64)> = [("א", 100.0, 50.0)].into_iter().chain((0..14).map(|i| ("7", 27.0 + 5.0 * i as f64, 50.0))).chain([("ב", 20.0, 50.0)]).collect();
        assert_eq!(lines(&long), ["א 77777777777777 ב"]);
    }

    #[test]
    fn columns_of_letters() {
        assert_eq!(lines(&[("東", 100.0, 50.0), ("京", 100.0, 60.0), ("で", 100.0, 70.0), ("水", 80.0, 50.0), ("曜", 80.0, 60.0)]), ["東京で", "水曜"]);
        assert_eq!(lines(&[("東", 100.0, 50.0), ("京", 105.0, 50.0), ("で", 100.0, 66.0), ("水", 105.0, 66.0)]), ["東京", "で水"]);
    }
}
