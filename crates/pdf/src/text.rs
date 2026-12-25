//! The text of a page: letters scattered over the paper, put back into words and lines.

use crate::wire::{Line, Look, Word};
use hayro_interpret::{
    BlendMode, ClipPath, Device, DrawMode, DrawProps, ImageDrawProps, SoftMask,
    font::{Glyph, GlyphRun},
    hayro_cmap::BfString,
    kurbo::{Affine, BezPath, Point, Vec2},
};

/// More letters than that on one page nobody reads.
const LETTERS: usize = 400_000;

/// Collects the text and paints nothing.
#[derive(Default)]
pub struct Scribe {
    size: (f64, f64),
    lines: Vec<Line>,
    /// The line being written.
    open: Option<Open>,
    left: usize,
}

struct Open {
    line: Line,
    start: Point,
    way: Vec2,
    /// How far along the line the last letter reaches, and where and what it was.
    end: f64,
    last: (Point, String),
}

impl Open {
    fn ends_with_space(&self) -> bool {
        self.line.words.last().is_none_or(|w| w.text.ends_with(char::is_whitespace))
    }

    /// Writes a letter at the distance `at` from the start.
    fn write(&mut self, text: &str, at: f64) {
        let blank = text.chars().all(char::is_whitespace);
        if self.ends_with_space() && !blank || self.line.words.is_empty() {
            self.line.words.push(Word { text: String::new(), at: at as f32 });
        }
        let word = self.line.words.last_mut().unwrap();
        // Several spaces in a row are only wide.
        if !blank {
            word.text.push_str(text);
        } else if !word.text.ends_with(' ') {
            word.text.push(' ');
        }
    }
}

impl Scribe {
    pub fn new(size: (f32, f32)) -> Scribe {
        Scribe { size: (size.0 as f64, size.1 as f64), left: LETTERS, ..Scribe::default() }
    }

    pub fn finish(mut self) -> Vec<Line> {
        self.close();
        self.lines
    }

    fn close(&mut self) {
        let Some(o) = self.open.take() else { return };
        let mut line = o.line;
        line.width = o.end as f32;
        if let Some(w) = line.words.last_mut() {
            w.text.truncate(w.text.trim_end().len());
        }
        line.words.retain(|w| !w.text.is_empty());
        // Some programs make letters bold by writing the line twice.
        let near = |l: &Line| (l.at.0 - line.at.0).hypot(l.at.1 - line.at.1) < line.size * 0.15;
        if !line.words.is_empty() && !self.lines.last().is_some_and(|l| near(l) && l.words.iter().map(|w| &w.text).eq(line.words.iter().map(|w| &w.text))) {
            self.lines.push(line);
        }
    }

    fn letter(&mut self, text: String, m: Affine, advance: f64, look: Look) {
        let at = m * Point::ZERO;
        let along = m * Point::new(1.0, 0.0) - at;
        let size = (m * Point::new(0.0, 1000.0) - at).hypot();
        let inside = (0.0..=self.size.0).contains(&at.x) && (0.0..=self.size.1).contains(&at.y);
        if text.is_empty() || !inside || along.hypot() <= 0.0 || !(0.1..1e5).contains(&size) || self.left == 0 {
            return;
        }
        self.left -= 1;
        let way = along / along.hypot();
        let width = advance.max(0.0) * along.hypot();
        if let Some(o) = &mut self.open {
            let old = o.line.size as f64;
            let (by, twice) = (at - o.start, (at - o.last.0).hypot() < old * 0.1 && o.last.1 == text);
            if twice {
                return;
            }
            let (to, off, gap) = (by.dot(o.way), by.cross(o.way).abs(), by.dot(o.way) - o.end);
            let alike = way.dot(o.way) > 0.99 && (0.4..2.5).contains(&(size / old));
            if alike && off < old * 0.5 && (-0.8 * old..3.0 * old).contains(&gap) {
                if gap > 0.12 * old.min(size) && !o.ends_with_space() {
                    o.write(" ", o.end);
                }
                o.write(&text, to);
                (o.end, o.last) = (o.end.max(to + width), (at, text));
                return;
            }
        }
        self.close();
        // No line starts with a space.
        if text.trim().is_empty() {
            return;
        }
        let line = Line { at: (at.x as f32, at.y as f32), way: (way.x as f32, way.y as f32), size: size as f32, width: 0.0, look, words: vec![] };
        let mut o = Open { line, start: at, way, end: width, last: (at, text.clone()) };
        o.write(&text, 0.0);
        self.open = Some(o);
    }
}

/// The letters of a ligature.
fn apart(c: char) -> Option<&'static str> {
    ["ff", "fi", "fl", "ffi", "ffl", "st", "st"].get((c as usize).checked_sub(0xFB00)?).copied()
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
                Some(BfString::Char(c)) => c.to_string(),
                Some(BfString::String(s)) => s,
                None => continue,
            };
            let advance = match &**g {
                Glyph::Outline(o) => o.advance_width(),
                Glyph::Type3(t) => t.advance_width(),
            };
            // No-break spaces are spaces and joined letters are letters to whoever searches or copies.
            let text = text.chars().map(|c| if c.is_whitespace() { ' ' } else { c }).filter(|c| !c.is_control()).fold(String::new(), |t, c| t + apart(c).unwrap_or(c.encode_utf8(&mut [0; 4])));
            self.letter(text, props.transform * g.transform(), advance.unwrap_or(0.0) as f64, look);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(letters: &[(&str, f64, f64)]) -> Vec<String> {
        let mut s = Scribe::new((600.0, 800.0));
        // Letters of 10 points, each half as wide.
        letters.iter().for_each(|(t, x, y)| s.letter(t.to_string(), Affine::new([0.01, 0.0, 0.0, -0.01, *x, *y]), 500.0, Look::default()));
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
}
