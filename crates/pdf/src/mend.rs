//! Embedded TrueType fonts whose table of places is wrong in ways that others forgive.
//!
//! The table has only the start of every letter, and the next start is meant to be its end. Some programs that print
//! bank statements shuffle the letters, and then half of them have an end before their start. Others
//! write the size of its numbers with the bytes swapped.

use hayro_interpret::kurbo::BezPath;
use skrifa::{
    FontRef, GlyphId, MetadataProvider,
    instance::{LocationRef, Size},
    outline::{DrawSettings, OutlinePen},
};

struct Pen(BezPath);

impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to((x, y));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to((x, y));
    }
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
        self.0.quad_to((a, b), (x, y));
    }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        self.0.curve_to((a, b), (c, d), (x, y));
    }
    fn close(&mut self) {
        self.0.close_path();
    }
}

fn number(d: &[u8], at: usize, len: usize) -> Option<usize> {
    Some(d.get(at..at.checked_add(len)?)?.iter().fold(0, |n, b| n << 8 | *b as usize))
}

/// The font with its letters in order and in long numbers, or nothing when it is fine, or when something else is wrong with it.
pub fn mended(d: &[u8]) -> Option<Vec<u8>> {
    let count = number(d, 4, 2)?;
    let tables: Vec<(&[u8], &[u8])> = (0..count).filter_map(|i| {
        let at = 12 + 16 * i;
        let (from, len) = (number(d, at + 8, 4)?, number(d, at + 12, 4)?);
        // The last table may be cut off.
        Some((d.get(at..at + 4)?, d.get(from..from.checked_add(len)?.min(d.len()))?))
    }).collect();
    let table = |name: &[u8]| tables.iter().find(|t| t.0 == name).map(|t| t.1);
    let (mut head, places, glyf) = (table(b"head")?.to_vec(), table(b"loca")?, table(b"glyf")?);
    let form = number(&head, 50, 2)?;
    let long = form != 0;
    let letters = number(table(b"maxp")?, 4, 2)?;
    let starts: Vec<usize> = (0..=letters).map_while(|i| if long { number(places, i * 4, 4) } else { number(places, i * 2, 2).map(|v| v * 2) }).collect();
    if starts.is_sorted() && form <= 1 {
        return None;
    }
    let mut ends = starts.clone();
    ends.push(glyf.len());
    ends.sort_unstable();
    let (mut new, mut loca) = (Vec::with_capacity(glyf.len()), Vec::new());
    for i in 0..letters {
        loca.extend((new.len() as u32).to_be_bytes());
        let Some(&from) = starts.get(i).filter(|_| starts.get(i + 1) != starts.get(i)) else { continue };
        // It ends where the next one lies, whichever that is. Many letters in one place would make the font grow without end.
        let to = ends[ends.partition_point(|&e| e <= from).min(ends.len() - 1)];
        if new.len() < 2 * glyf.len() {
            new.extend(glyf.get(from..to).unwrap_or_default());
        }
    }
    loca.extend((new.len() as u32).to_be_bytes());
    head[50..52].copy_from_slice(&[0, 1]);
    let own = |t: &(&[u8], &'_ [u8])| match t.0 {
        b"head" => head.clone(),
        b"loca" => loca.clone(),
        b"glyf" => new.clone(),
        _ => t.1.to_vec(),
    };
    let mut out = [&d[..4], &(tables.len() as u16).to_be_bytes(), &[0; 6]].concat();
    let mut body = vec![];
    for t in &tables {
        let data = own(t);
        out.extend(t.0);
        out.extend([0; 4]);
        out.extend(((12 + 16 * tables.len() + body.len()) as u32).to_be_bytes());
        out.extend((data.len() as u32).to_be_bytes());
        body.extend(data);
        body.resize(body.len().next_multiple_of(4), 0);
    }
    out.extend(body);
    Some(out)
}

/// The shape of a letter, a thousand units large like all others.
pub fn outline(font: &[u8], letter: u32) -> Option<BezPath> {
    let font = FontRef::new(font).ok()?;
    let mut pen = Pen(BezPath::new());
    font.outline_glyphs().get(GlyphId::new(letter))?.draw(DrawSettings::unhinted(Size::new(1000.0), LocationRef::default()), &mut pen).ok()?;
    Some(pen.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two triangles, the second half as large.
    fn font(places: [u16; 3]) -> Vec<u8> {
        let triangle = |size: u8| [&[0, 1, 0, 0, 0, 0, 0, size, 0, size, 0, 2, 0, 0][..], &[0x37, 0x37, 0x37], &[0, size, size], &[0, size, 0], &[0]].concat();
        let mut head = vec![0; 54];
        head[18..20].copy_from_slice(&1000u16.to_be_bytes());
        let mut hhea = vec![0; 36];
        hhea[35] = 2;
        let tables: [(&[u8], Vec<u8>); 6] = [
            (b"glyf", [triangle(100), triangle(50)].concat()),
            (b"head", head),
            (b"hhea", hhea),
            (b"hmtx", vec![0; 8]),
            (b"loca", places.iter().flat_map(|p| p.to_be_bytes()).collect()),
            (b"maxp", [&[0, 1, 0, 0, 0, 2][..], &[0; 26]].concat()),
        ];
        let mut out = [&[0, 1, 0, 0, 0, 6][..], &[0; 6]].concat();
        let mut at = 12 + 16 * 6;
        for (name, t) in &tables {
            out.extend([*name, &[0; 4], &(at as u32).to_be_bytes(), &(t.len() as u32).to_be_bytes()].concat());
            at += t.len();
        }
        tables.iter().for_each(|t| out.extend(&t.1));
        out
    }

    #[test]
    fn letters_out_of_order() {
        use hayro_interpret::kurbo::Shape;
        let width = |f: &[u8], n| outline(f, n).unwrap().bounding_box().width();
        assert!(mended(&font([0, 12, 24])).is_none());
        let f = mended(&font([12, 0, 24])).unwrap();
        assert_eq!((width(&f, 0), width(&f, 1)), (100.0, 200.0));
        // Whatever is wrong with it, it ends with an answer.
        let bad = font([12, 0, 0xFFFF]);
        _ = mended(&bad).map(|f| outline(&f, 0));
        for i in 0..bad.len() {
            _ = mended(&bad[..i]);
            let mut b = bad.clone();
            b[i] ^= 0xFF;
            _ = mended(&b).map(|f| (outline(&f, 0), outline(&f, 1)));
        }
    }
}
