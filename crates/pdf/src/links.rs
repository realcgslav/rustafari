//! Links to pages of the same file and to the web. Everything else a PDF can ask for on a click, such as starting a program,
//! running a script or sending a form, is left out here, so the browser never hears of it.

use crate::wire::{Link, Target};
use hayro_interpret::{
    RectExt, TransformExt,
    hayro_syntax::{
        Pdf,
        object::{Array, Dict, MaybeRef, Name, Number, Object, ObjectIdentifier, Rect, String as Text},
        page::Page,
    },
};
use std::collections::HashMap;

/// More links on a page than that, and more steps on the way to a named place, mean a mistake.
const LINKS: usize = 5000;
const STEPS: usize = 2000;

pub struct Links<'a> {
    pdf: &'a Pdf,
    numbers: HashMap<ObjectIdentifier, u32>,
}

/// The file's root.
fn root(pdf: &Pdf) -> Option<Dict<'_>> {
    pdf.xref().get::<Dict<'_>>(pdf.xref().root_id())
}

/// Text of a PDF: UTF-16 or UTF-8 with a mark, or else nearly Latin-1.
pub fn words(b: &[u8]) -> String {
    match b {
        [0xFE, 0xFF, rest @ ..] => String::from_utf16_lossy(&rest.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c)).collect::<Vec<_>>()),
        [0xFF, 0xFE, rest @ ..] => String::from_utf16_lossy(&rest.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect::<Vec<_>>()),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8(b.to_vec()).unwrap_or_else(|_| b.iter().map(|&c| c as char).collect()),
    }
}

impl<'a> Links<'a> {
    pub fn new(pdf: &'a Pdf) -> Links<'a> {
        let numbers = pdf.pages().iter().enumerate().filter_map(|(i, p)| Some((p.raw().obj_id()?, i as u32))).collect();
        Links { pdf, numbers }
    }

    pub fn of(&self, page: &Page<'a>) -> Vec<Link> {
        let m = page.initial_transform(true).to_kurbo();
        let Some(all) = page.raw().get::<Array<'_>>("Annots") else { return vec![] };
        let link = |d: Dict<'a>| {
            let to = self.target(&d).filter(|_| d.get::<Name<'_>>("Subtype").is_some_and(|n| n.as_str() == "Link"))?;
            let r = m.transform_rect_bbox(d.get::<Rect>("Rect")?.to_kurbo());
            Some(Link { place: [r.x0, r.y0, r.width(), r.height()].map(|v| v as f32), to })
        };
        all.filter_iter::<Dict<'_>>().filter_map(link).take(LINKS).collect()
    }

    fn target(&self, link: &Dict<'a>) -> Option<Target> {
        if let Some(to) = link.get::<Object<'_>>("Dest") {
            return self.place(to, 0);
        }
        let act = link.get::<Dict<'_>>("A")?;
        match act.get::<Name<'_>>("S")?.as_str() {
            "GoTo" => self.place(act.get::<Object<'_>>("D")?, 0),
            "URI" => {
                let url = words(act.get::<Text<'_>>("URI")?.as_bytes());
                let url = url.trim();
                let safe = ["http://", "https://", "mailto:"].iter().any(|s| url.get(..s.len()).is_some_and(|u| u.eq_ignore_ascii_case(s)));
                (safe && url.len() < 8192).then(|| Target::Url(url.into()))
            }
            _ => None,
        }
    }

    /// A page with a height on it, straight away or behind a name.
    fn place(&self, to: Object<'a>, depth: u8) -> Option<Target> {
        if depth > 4 {
            return None;
        }
        match to {
            Object::Array(a) => {
                let page = match a.raw_iter().next()? {
                    MaybeRef::Ref(r) => *self.numbers.get(&r.into())?,
                    MaybeRef::NotRef(Object::Number(n)) => u32::try_from(n.as_i64()).ok()?,
                    _ => return None,
                };
                let own = self.pdf.pages().get(page as usize)?;
                let how = a.raw_iter().nth(1).and_then(|o| if let MaybeRef::NotRef(Object::Name(n)) = o { Some(n.as_str().to_owned()) } else { None });
                let number = |i: usize| a.raw_iter().nth(i).and_then(|o| if let MaybeRef::NotRef(Object::Number(n)) = o { Some(Number::as_f64(&n)) } else { None });
                let top = match how.as_deref() {
                    Some("XYZ") => number(3),
                    Some("FitH" | "FitBH") => number(2),
                    Some("FitR") => number(5),
                    _ => None,
                };
                let y = top.map_or(0.0, |y| (own.initial_transform(true).to_kurbo() * hayro_interpret::kurbo::Point::new(own.intersected_crop_box().x0, y)).y);
                Some(Target::Page(page, y.max(0.0) as f32))
            }
            Object::Dict(d) => self.place(d.get::<Object<'_>>("D")?, depth + 1),
            Object::Name(n) => self.place(root(self.pdf)?.get::<Dict<'_>>("Dests")?.get::<Object<'_>>(&*n)?, depth + 1),
            Object::String(s) => self.place(self.named(s.as_bytes())?, depth + 1),
            _ => None,
        }
    }

    /// Looks a name up in the tree of names.
    fn named(&self, name: &[u8]) -> Option<Object<'a>> {
        let mut left = vec![root(self.pdf)?.get::<Dict<'_>>("Names")?.get::<Dict<'_>>("Dests")?];
        for _ in 0..STEPS {
            let node = left.pop()?;
            if let Some(names) = node.get::<Array<'_>>("Names") {
                let mut all = names.iter::<Object<'_>>();
                while let (Some(key), Some(to)) = (all.next(), all.next()) {
                    if matches!(&key, Object::String(k) if k.as_bytes() == name) {
                        return Some(to);
                    }
                }
            }
            // A branch says which names are in it.
            let holds = |d: &Dict<'_>| {
                let ends: Option<Vec<Vec<u8>>> = d.get::<Array<'_>>("Limits").map(|l| l.filter_iter::<Text<'_>>().map(|t| t.as_bytes().to_vec()).collect());
                ends.is_none_or(|e| e.len() != 2 || (&*e[0]..=&*e[1]).contains(&name))
            };
            if let Some(kids) = node.get::<Array<'_>>("Kids") {
                left.extend(kids.filter_iter::<Dict<'_>>().filter(holds));
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::words;

    #[test]
    fn titles_in_every_writing() {
        assert_eq!(words(b"\xFE\xFF\x01\x41\x00\xF3"), "Łó");
        assert_eq!(words(b"\xFF\xFE\x41\x01"), "Ł");
        assert_eq!(words("Łódź".as_bytes()), "Łódź");
        assert_eq!(words(b"caf\xE9"), "café");
    }
}
