//! Fonty: dobór kroju, shaping i rasteryzacja glifów.

use std::{
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
    sync::Arc,
};
use swash::{
    CacheKey, FontRef,
    scale::{Render, ScaleContext, Source, StrikeWith, image::Content},
    shape::ShapeContext,
    text::Script,
    zeno::{Format, PathData},
};
pub use swash::zeno::{Command, Vector};

/// Krój trzymany przez mapowanie pliku. Strony pamięci współdzielimy z innymi programami.
pub struct Face {
    data: Arc<dyn AsRef<[u8]> + Send + Sync>,
    offset: u32,
    key: CacheKey,
    /// Pogrubienie i pochylenie dorabiane, gdy rodzina nie ma takiego kroju.
    fake_bold: bool,
    fake_italic: bool,
    /// Ustawienie osi `wght` fontu zmiennego.
    weight_axis: Option<f32>,
    pub id: u32,
}

impl Face {
    fn font(&self) -> FontRef<'_> {
        FontRef { data: (*self.data).as_ref(), offset: self.offset, key: self.key }
    }

    fn variations(&self) -> impl Iterator<Item = (&'static str, f32)> + Clone {
        self.weight_axis.into_iter().map(|w| ("wght", w))
    }

    fn has(&self, c: char) -> bool {
        self.font().charmap().map(c) != 0
    }
}

/// Rozmiar, od którego liczą się szerokości znaków. Chromium ucina go do 0,01 px, a FreeType do 1/64 px,
/// i od tych ułamków zależy, czy słowo zmieści się w wierszu.
fn advance_size(size: f32) -> f32 {
    (((size * 100.0).floor() / 100.0 * 64.0).floor() / 64.0).max(1e-3)
}

/// Opis fontu z CSS.
#[derive(Clone, PartialEq, Debug)]
pub struct Spec<'a> {
    pub families: &'a [Box<str>],
    pub size: f32,
    pub weight: u16,
    pub italic: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub ascent: f32,
    pub descent: f32,
    pub line_gap: f32,
    pub x_height: f32,
    pub underline_offset: f32,
    pub underline_size: f32,
}

impl Metrics {
    /// Wysokość linii dla `line-height: normal`.
    pub fn line_height(&self) -> f32 {
        self.ascent + self.descent + self.line_gap
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glyph {
    pub id: u16,
    pub x: f32,
    pub y: f32,
    pub advance: f32,
    /// Początek klastra w bajtach tekstu.
    pub cluster: u32,
}

/// Fragment tekstu złożony jednym krojem.
#[derive(Clone)]
pub struct Run {
    pub face: Rc<Face>,
    pub glyphs: Vec<Glyph>,
}

pub struct Bitmap {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    /// Jeden bajt pokrycia albo cztery bajty RGBA na piksel.
    pub color: bool,
    pub data: Vec<u8>,
}

type MatchKey = (Vec<Box<str>>, u16, bool);

struct Inner {
    db: fontdb::Database,
    faces: Vec<Rc<Face>>,
    by_id: HashMap<(fontdb::ID, bool, bool, u16), Rc<Face>>,
    matches: HashMap<MatchKey, Rc<[Rc<Face>]>>,
    fallback: HashMap<(char, bool), Option<Rc<Face>>>,
    shape: ShapeContext,
    scale: ScaleContext,
}

/// Fonty całego procesu. Baza systemowa ładuje się przy pierwszym użyciu.
pub struct Fonts(RefCell<Inner>);

/// Zamienniki znanych rodzin o tych samych wymiarach znaków. Dzięki nim układ strony zgadza się z Windows i macOS.
const SUBSTITUTES: &[(&str, &[&str])] = &[
    ("arial", &["Liberation Sans", "Arimo", "Helvetica", "Nimbus Sans"]),
    ("helvetica", &["Liberation Sans", "Arimo", "Arial", "Nimbus Sans"]),
    ("helvetica neue", &["Liberation Sans", "Arimo", "Arial"]),
    ("times new roman", &["Liberation Serif", "Tinos", "Times", "Nimbus Roman"]),
    ("times", &["Liberation Serif", "Tinos", "Times New Roman", "Nimbus Roman"]),
    ("courier new", &["Liberation Mono", "Cousine", "Courier", "Nimbus Mono PS"]),
    ("courier", &["Liberation Mono", "Cousine", "Courier New", "Nimbus Mono PS"]),
    ("calibri", &["Carlito"]),
    ("cambria", &["Caladea"]),
    ("sans-serif", &["Arial", "Liberation Sans", "DejaVu Sans", "Noto Sans"]),
    ("serif", &["Times New Roman", "Liberation Serif", "DejaVu Serif", "Noto Serif"]),
    ("monospace", &["Liberation Mono", "Consolas", "DejaVu Sans Mono", "Noto Sans Mono"]),
    ("system-ui", &["Adwaita Sans", "Segoe UI", "Cantarell", "Noto Sans", "Arial", "Liberation Sans"]),
    ("ui-monospace", &["Adwaita Mono", "Cascadia Mono", "Liberation Mono"]),
    ("emoji", &["Noto Color Emoji", "Segoe UI Emoji"]),
];

/// Rodziny ogólne, które oznaczają to samo co inne z tabeli.
const GENERIC: &[(&str, &str)] =
    &[("ui-sans-serif", "system-ui"), ("-apple-system", "system-ui"), ("blinkmacsystemfont", "system-ui"), ("ui-serif", "serif"), ("fantasy", "sans-serif"), ("cursive", "sans-serif")];

impl Default for Fonts {
    fn default() -> Self {
        Self::system()
    }
}

impl Fonts {
    pub fn system() -> Self {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        Fonts(RefCell::new(Inner {
            db,
            faces: Vec::new(),
            by_id: HashMap::new(),
            matches: HashMap::new(),
            fallback: HashMap::new(),
            shape: ShapeContext::new(),
            scale: ScaleContext::new(),
        }))
    }

    /// Dodaje font ze strony (`@font-face`) pod podaną nazwą rodziny.
    pub fn add_web_font(&self, family: &str, weight: Option<u16>, italic: bool, data: Vec<u8>) {
        let inner = &mut *self.0.borrow_mut();
        let ids = inner.db.load_font_source(fontdb::Source::Binary(Arc::new(data)));
        for id in ids {
            let Some(mut info) = inner.db.face(id).cloned() else { continue };
            inner.db.remove_face(id);
            info.families = vec![(family.to_owned(), fontdb::Language::English_UnitedStates)];
            info.weight = fontdb::Weight(weight.unwrap_or(info.weight.0));
            info.style = if italic { fontdb::Style::Italic } else { fontdb::Style::Normal };
            inner.db.push_face_info(info);
        }
        inner.matches.clear();
    }

    pub fn face(&self, id: u32) -> Rc<Face> {
        self.0.borrow().faces[id as usize].clone()
    }

    pub fn metrics(&self, spec: &Spec) -> Metrics {
        let inner = &mut *self.0.borrow_mut();
        let faces = inner.matching(spec);
        let Some(face) = faces.first() else {
            let s = spec.size;
            return Metrics { ascent: s * 0.8, descent: s * 0.2, line_gap: 0.0, x_height: s * 0.5, underline_offset: -s * 0.1, underline_size: s * 0.05 };
        };
        let m = face.font().metrics(&[]).scale(spec.size);
        // Chrome zaokrągla te wartości, więc linie trafiają w całe piksele.
        Metrics {
            ascent: m.ascent.round(),
            descent: m.descent.round(),
            line_gap: m.leading.round(),
            x_height: m.x_height,
            underline_offset: m.underline_offset,
            underline_size: m.stroke_size,
        }
    }

    /// Dzieli tekst na fragmenty o wspólnym kroju i układa w nich glify od `x = 0`.
    pub fn shape(&self, text: &str, spec: &Spec) -> Vec<Run> {
        let inner = &mut *self.0.borrow_mut();
        let faces = inner.matching(spec);
        let mut spans: Vec<(usize, Rc<Face>, Script)> = Vec::new();
        for (i, c) in text.char_indices() {
            use swash::text::Codepoint;
            let script = c.script();
            let neutral = matches!(script, Script::Common | Script::Inherited | Script::Unknown);
            // Znaki łączące i selektory wariantów muszą zostać w kroju poprzedzającego je znaku.
            if let Some(last) = spans.last_mut()
                && (script == Script::Inherited || matches!(c, '\u{200D}' | '\u{FE0E}' | '\u{FE0F}') || neutral && last.1.has(c) && !is_emoji(c))
            {
                continue;
            }
            let Some(face) = inner.face_for(c, &faces) else { continue };
            match spans.last_mut() {
                Some(last) if Rc::ptr_eq(&last.1, &face) && (neutral || last.2 == script || last.2 == Script::Common) => {
                    if !neutral {
                        last.2 = script;
                    }
                }
                _ => spans.push((i, face, if neutral { Script::Common } else { script })),
            }
        }
        if let Some(first) = spans.first_mut() {
            first.0 = 0;
        }
        let mut runs = Vec::with_capacity(spans.len());
        let mut x = 0.0;
        for i in 0..spans.len() {
            let (start, face, script) = &spans[i];
            let end = spans.get(i + 1).map_or(text.len(), |s| s.0);
            let script = if *script == Script::Common { Script::Latin } else { *script };
            let mut shaper = inner.shape.builder(face.font()).script(script).size(advance_size(spec.size)).variations(face.variations()).build();
            shaper.add_str(&text[*start..end]);
            let mut glyphs = Vec::with_capacity(end - start);
            shaper.shape_with(|cluster| {
                for g in cluster.glyphs {
                    glyphs.push(Glyph { id: g.id, x: x + g.x, y: -g.y, advance: g.advance, cluster: *start as u32 + cluster.source.start });
                    x += g.advance;
                }
            });
            runs.push(Run { face: face.clone(), glyphs });
        }
        runs
    }

    pub fn width(&self, text: &str, spec: &Spec) -> f32 {
        self.shape(text, spec).iter().flat_map(|r| &r.glyphs).map(|g| g.advance).sum()
    }

    /// Kontur glifu z osią y skierowaną w górę, dla tekstu w SVG. Pusty, gdy glif jest obrazkiem.
    pub fn outline(&self, face: &Face, glyph: u16, size: f32) -> Vec<Command> {
        let inner = &mut *self.0.borrow_mut();
        let mut scaler = inner.scale.builder(face.font()).size(size).hint(false).variations(face.variations()).build();
        let Some(mut outline) = scaler.scale_outline(glyph) else { return Vec::new() };
        if face.fake_bold {
            outline.embolden(size / 48.0, size / 48.0);
        }
        if face.fake_italic {
            outline.transform(&slant());
        }
        outline.path().commands().collect()
    }

    /// Obraz glifu. `sub` to przesunięcie w poziomie o ułamek piksela, które wygładza odstępy.
    pub fn rasterize(&self, face: &Face, glyph: u16, size: f32, sub: f32) -> Option<Bitmap> {
        if size <= 0.0 {
            return None; // Rozmiar 0 oznacza w `swash` brak skalowania.
        }
        let inner = &mut *self.0.borrow_mut();
        let mut scaler = inner.scale.builder(face.font()).size(size).hint(false).variations(face.variations()).build();
        let mut render = Render::new(&[Source::ColorOutline(0), Source::ColorBitmap(StrikeWith::BestFit), Source::Outline]);
        render.format(Format::Alpha).offset(Vector::new(sub, 0.0));
        if face.fake_bold {
            render.embolden(size / 48.0);
        }
        if face.fake_italic {
            render.transform(Some(slant()));
        }
        let img = render.render(&mut scaler, glyph)?;
        let p = img.placement;
        Some(Bitmap { left: p.left, top: p.top, width: p.width, height: p.height, color: img.content == Content::Color, data: img.data })
    }
}

/// Pochylenie dorabiane krojom bez kursywy.
fn slant() -> swash::zeno::Transform {
    swash::zeno::Transform::skew(swash::zeno::Angle::from_degrees(14.0), swash::zeno::Angle::ZERO)
}

fn is_emoji(c: char) -> bool {
    matches!(c as u32, 0x1F000..=0x1FAFF | 0x2600..=0x27BF | 0x2B00..=0x2BFF)
}

impl Inner {
    /// Kroje pasujące do kolejnych rodzin z CSS. Lista nigdy nie jest pusta, jeśli system ma jakikolwiek font.
    fn matching(&mut self, spec: &Spec) -> Rc<[Rc<Face>]> {
        let key = (spec.families.to_vec(), spec.weight, spec.italic);
        if let Some(m) = self.matches.get(&key) {
            return m.clone();
        }
        let mut faces: Vec<Rc<Face>> = Vec::new();
        for family in spec.families.iter().map(|f| &**f).chain(["serif"]) {
            if let Some(f) = self.family(family, spec) {
                faces.push(f);
            }
        }
        if faces.is_empty() {
            let any = self.db.faces().next().map(|f| f.id);
            faces.extend(any.and_then(|id| self.load(id, spec)));
        }
        let faces: Rc<[Rc<Face>]> = faces.into();
        self.matches.insert(key, faces.clone());
        faces
    }

    fn family(&mut self, name: &str, spec: &Spec) -> Option<Rc<Face>> {
        let lower = name.to_ascii_lowercase();
        let lower = GENERIC.iter().find(|g| g.0 == lower).map_or(lower.as_str(), |g| g.1);
        let subs = SUBSTITUTES.iter().find(|s| s.0 == lower).map_or(&[][..], |s| s.1);
        [name].into_iter().chain(subs.iter().copied()).find_map(|n| {
            let id = self.query(n, spec)?;
            self.load(id, spec)
        })
    }

    fn query(&self, family: &str, spec: &Spec) -> Option<fontdb::ID> {
        // Nazwy rodzin w CSS nie rozróżniają wielkości liter, a w bazie tak.
        let exact = self.db.faces().flat_map(|f| &f.families).find(|f| f.0.eq_ignore_ascii_case(family))?.0.as_str();
        self.db.query(&fontdb::Query {
            families: &[fontdb::Family::Name(exact)],
            weight: fontdb::Weight(spec.weight),
            stretch: fontdb::Stretch::Normal,
            style: if spec.italic { fontdb::Style::Italic } else { fontdb::Style::Normal },
        })
    }

    fn load(&mut self, id: fontdb::ID, spec: &Spec) -> Option<Rc<Face>> {
        let info = self.db.face(id)?;
        let (weight, upright) = (info.weight.0, info.style == fontdb::Style::Normal);
        let index = info.index as usize;
        // SAFETY: pliki fontów mapujemy tylko do odczytu. Zakładamy, że nikt ich nie skraca w trakcie pracy,
        // tak samo jak robią to inne przeglądarki i fontconfig.
        let (data, _) = unsafe { self.db.make_shared_face_data(id)? };
        let font = FontRef::from_index((*data).as_ref(), index)?;
        let axis = font.variations().find(|v| v.tag() == swash::tag_from_bytes(b"wght"));
        let weight_axis = axis.map(|a| (spec.weight as f32).clamp(a.min_value(), a.max_value()));
        let fake_bold = weight_axis.is_none() && spec.weight >= 600 && weight < 600;
        let fake_italic = spec.italic && upright;
        let key = (id, fake_bold, fake_italic, weight_axis.unwrap_or(0.0) as u16);
        if let Some(f) = self.by_id.get(&key) {
            return Some(f.clone());
        }
        let (offset, cache) = (font.offset, font.key);
        let face = Rc::new(Face { data, offset, key: cache, fake_bold, fake_italic, weight_axis, id: self.faces.len() as u32 });
        self.faces.push(face.clone());
        self.by_id.insert(key, face.clone());
        Some(face)
    }

    /// Pierwszy krój, który ma dany znak. Gdy żaden z listy go nie ma, szuka w całym systemie.
    fn face_for(&mut self, c: char, faces: &[Rc<Face>]) -> Option<Rc<Face>> {
        let emoji = is_emoji(c);
        if !emoji && let Some(f) = faces.iter().find(|f| f.has(c)) {
            return Some(f.clone());
        }
        if let Some(f) = self.fallback.get(&(c, emoji)) {
            return f.clone().or_else(|| faces.first().cloned());
        }
        let spec = Spec { families: &[], size: 16.0, weight: 400, italic: false };
        let mut found = if emoji { self.family("emoji", &spec).filter(|f| f.has(c)) } else { None };
        if found.is_none() && !c.is_control() {
            let ids: Vec<_> = self.db.faces().filter(|f| f.weight.0 == 400 && f.style == fontdb::Style::Normal).map(|f| f.id).collect();
            let id = ids.into_iter().find(|&id| {
                self.db.with_face_data(id, |d, i| FontRef::from_index(d, i as usize).is_some_and(|f| f.charmap().map(c) != 0)) == Some(true)
            });
            found = id.and_then(|id| self.load(id, &spec));
        }
        self.fallback.insert((c, emoji), found.clone());
        found.or_else(|| faces.first().cloned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sklada_mierzy_i_rysuje() {
        let fonts = Fonts::system();
        let fam: Vec<Box<str>> = vec!["Arial".into()];
        let spec = Spec { families: &fam, size: 16.0, weight: 400, italic: false };
        // Wzorzec: Arial ma szerokość „M” równą 1706/2048 em, a „i” 455/2048 em.
        assert!((fonts.width("M", &spec) - 16.0 * 1706.0 / 2048.0).abs() < 0.05);
        assert!((fonts.width("iii", &spec) - 48.0 * 455.0 / 2048.0).abs() < 0.05);
        let m = fonts.metrics(&spec);
        assert_eq!((m.ascent, m.descent), (14.0, 3.0));

        let runs = fonts.shape("Zażółć 😀 gęślą", &spec);
        assert!(runs.len() >= 3, "emoji ma osobny krój");
        assert!(runs.iter().flat_map(|r| &r.glyphs).all(|g| g.id != 0), "żaden znak nie może być pusty");
        let g = runs[0].glyphs[0];
        let b = fonts.rasterize(&runs[0].face, g.id, 16.0, 0.0).unwrap();
        assert!(!b.color && b.height >= 11 && b.data.iter().any(|&p| p > 200));
        let e = &runs[1];
        assert!(fonts.rasterize(&e.face, e.glyphs[0].id, 16.0, 0.0).unwrap().color);
    }

    #[test]
    fn pogrubienie_zmienia_kroj() {
        let fonts = Fonts::system();
        let w = |weight| fonts.width("Przeglądarka", &Spec { families: &["sans-serif".into()], size: 20.0, weight, italic: false });
        assert!(w(700) > w(400));
    }
}
