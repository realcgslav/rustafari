//! Fonty: dobór kroju, shaping i rasteryzacja glifów.

mod limits;
mod web;
mod woff;

pub use web::{Display, Source as FontSource, Tune, WebFace};
pub use woff::decode as decode_font;

use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::HashMap,
    panic::{AssertUnwindSafe, catch_unwind},
    rc::Rc,
    sync::Arc,
};
use swash::{
    CacheKey, FontRef, Tag,
    scale::{Render, ScaleContext, Source, StrikeWith, image::Content},
    shape::ShapeContext,
    text::Script,
    zeno::{Format, PathData},
};
use web::{Candidate, Web};
pub use swash::zeno::{Command, Vector};

/// Zawartość pliku z fontem.
pub type Data = Arc<dyn AsRef<[u8]> + Send + Sync>;

/// Krój z systemu (plik mapowany do pamięci, wspólny z innymi programami) albo ze strony.
#[derive(Clone)]
pub struct Face {
    data: Data,
    offset: u32,
    key: CacheKey,
    /// Pogrubienie i pochylenie dorabiane, gdy rodzina nie ma takiego kroju.
    fake_bold: bool,
    fake_italic: bool,
    /// Grubość, którą krój naprawdę ma.
    weight: u16,
    /// Ustawienia osi fontu zmiennego.
    axes: Vec<(Tag, f32)>,
    tune: Tune,
    /// Font pobrany z sieci.
    web: bool,
    /// Zajmuje miejsce, ale się nie rysuje.
    hidden: bool,
    /// Uszkodzony font wywołał błąd w bibliotece. Odtąd udajemy, że nie ma żadnych znaków.
    broken: Rc<Cell<bool>>,
    /// Wymiary w jednostkach fontu, odczytane przy pierwszym użyciu.
    units: OnceCell<Option<swash::Metrics>>,
    pub id: u32,
}

impl Face {
    /// `weight` i `italic` opisują krój, a `spec` to, czego chce strona.
    fn open(data: Data, index: usize, spec: &Spec, weight: (u16, u16), italic: bool) -> Option<Face> {
        let font = FontRef::from_index((*data).as_ref(), index)?;
        let axis = |tag: &[u8; 4]| font.variations().find(|v| v.tag() == swash::tag_from_bytes(tag));
        let mut applied = spec.weight.clamp(weight.0, weight.1.max(weight.0));
        let mut axes = Vec::new();
        if let Some(a) = axis(b"wght") {
            let v = (applied as f32).max(a.min_value()).min(a.max_value());
            applied = v as u16;
            axes.push((a.tag(), v));
        }
        let mut slanted = italic;
        if spec.italic {
            for (tag, v) in [(b"slnt", -14.0), (b"ital", 1.0)] {
                if let Some(a) = axis(tag) {
                    axes.push((a.tag(), f32::max(v, a.min_value()).min(a.max_value())));
                    slanted = true;
                }
            }
        }
        let (offset, key) = (font.offset, font.key);
        Some(Face {
            data,
            offset,
            key,
            fake_bold: spec.weight >= 600 && applied < 600,
            fake_italic: spec.italic && !slanted,
            weight: applied,
            axes,
            tune: Tune::default(),
            web: false,
            hidden: false,
            broken: Rc::default(),
            units: OnceCell::new(),
            id: 0,
        })
    }

    /// Dane fontu pobranego przez stronę. Znikają razem z nią.
    pub fn web_data(&self) -> Option<&Data> {
        self.web.then_some(&self.data)
    }

    pub fn metrics(&self, size: f32) -> Option<Metrics> {
        let units = (*self.units.get_or_init(|| self.guard(|| self.font().metrics(&[]))))?;
        let (tune, size) = (self.tune, size * self.tune.size);
        let m = units.scale(size);
        let pick = |own: Option<f32>, m: f32| own.map_or(m, |v| v * size);
        // Chrome zaokrągla te wartości, więc linie trafiają w całe piksele.
        Some(Metrics {
            ascent: pick(tune.ascent, m.ascent).round(),
            descent: pick(tune.descent, m.descent).round(),
            line_gap: pick(tune.line_gap, m.leading).round(),
            x_height: m.x_height,
            underline_offset: m.underline_offset,
            underline_size: m.stroke_size,
        })
    }

    fn font(&self) -> FontRef<'_> {
        FontRef { data: (*self.data).as_ref(), offset: self.offset, key: self.key }
    }

    /// Oś `opsz` ustawiamy jak Chrome tylko w fontach ze stron. Fonty bez tej osi ją pomijają.
    fn variations(&self, size: f32) -> impl Iterator<Item = (Tag, f32)> + Clone {
        self.axes.iter().copied().chain(self.web.then(|| (swash::tag_from_bytes(b"opsz"), size)))
    }

    fn has(&self, c: char) -> bool {
        !self.broken.get() && self.guard(|| self.font().charmap().map(c) != 0) == Some(true)
    }

    /// Font z sieci to wrogie dane. Panika w bibliotece ma wyłączyć font, a nie przeglądarkę.
    fn guard<T>(&self, f: impl FnOnce() -> T) -> Option<T> {
        if !self.web {
            return Some(f());
        }
        catch_unwind(AssertUnwindSafe(f)).inspect_err(|_| self.broken.set(true)).ok()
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

/// Część wspólna całego procesu.
struct System {
    db: fontdb::Database,
    last_id: u32,
    by_id: HashMap<(fontdb::ID, bool, bool, u16), Rc<Face>>,
    fallback: HashMap<(char, bool), Option<Rc<Face>>>,
    /// Wyniki szukania nazw z `local()`.
    locals: HashMap<(Box<str>, bool), Option<fontdb::ID>>,
    shape: ShapeContext,
    scale: ScaleContext,
}

/// Fonty widziane przez jedną stronę: wspólne systemowe i jej własne z `@font-face`.
/// Własne znikają razem ze stroną, a inne strony i interfejs ich nie widzą.
pub struct Fonts {
    sys: Rc<RefCell<System>>,
    web: RefCell<Web>,
}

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
        let sys = System { db, last_id: 0, by_id: HashMap::new(), fallback: HashMap::new(), locals: HashMap::new(), shape: ShapeContext::new(), scale: ScaleContext::new() };
        Fonts { sys: Rc::new(RefCell::new(sys)), web: RefCell::default() }
    }

    /// Dokłada krój do systemowych, na przykład Ahem w testach zgodności. Wołać przed pierwszym układaniem tekstu.
    pub fn install(&self, data: Vec<u8>) {
        self.sys.borrow_mut().db.load_font_data(data);
    }

    /// Osobny zestaw dla nowej strony.
    pub fn for_page(&self) -> Self {
        Fonts { sys: self.sys.clone(), web: RefCell::default() }
    }

    /// Ustawia reguły `@font-face` strony. Pobrane już fonty zostają.
    pub fn set_faces(&self, faces: Vec<WebFace>) {
        self.web.borrow_mut().set_faces(faces);
    }

    /// Adresy fontów, których zabrakło od ostatniego wywołania.
    pub fn take_wanted(&self) -> Vec<Rc<str>> {
        self.web.borrow_mut().take_wanted()
    }

    /// Przyjmuje font rozpakowany przez `decode_font` albo wiadomość, że się nie udało.
    pub fn loaded(&self, url: &str, data: Option<Vec<u8>>) {
        self.web.borrow_mut().loaded(url, data);
    }

    /// Zwalnia pamięć złożonych słów. Przydaje się tylko w trakcie ładowania, gdy strona układa się wiele razy.
    pub fn forget_words(&self) {
        self.web.borrow_mut().forget_words();
    }

    /// Czy jakiś font jest jeszcze w drodze.
    pub fn waiting(&self) -> bool {
        self.web.borrow().waiting()
    }

    /// Wymiary podstawowego kroju. Wysokość wiersza zależy od nich także tam, gdzie nie ma liter.
    pub fn metrics(&self, spec: &Spec) -> Metrics {
        let m = self.web.borrow_mut().primary(spec, &mut self.sys.borrow_mut()).and_then(|f| f.metrics(spec.size));
        let s = spec.size;
        m.unwrap_or(Metrics { ascent: s * 0.8, descent: s * 0.2, line_gap: 0.0, x_height: s * 0.5, underline_offset: -s * 0.1, underline_size: s * 0.05 })
    }

    /// Dzieli tekst na fragmenty o wspólnym kroju i układa w nich glify od `x = 0`.
    pub fn shape(&self, text: &str, spec: &Spec) -> Vec<Run> {
        // Uszkodzony font po pierwszym błędzie nie ma już żadnych znaków, więc następna próba weźmie inny krój.
        loop {
            if let Some(runs) = self.try_shape(text, spec) {
                return runs;
            }
        }
    }

    fn try_shape(&self, text: &str, spec: &Spec) -> Option<Vec<Run>> {
        let (sys, web) = (&mut *self.sys.borrow_mut(), &mut *self.web.borrow_mut());
        if let Some(runs) = web.word(text, spec, sys) {
            return Some(runs);
        }
        let faces = web.matching(spec, sys);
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
            let Some(face) = face_for(c, &faces, web, sys) else { continue };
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
            let size = advance_size(spec.size * face.tune.size);
            let mut glyphs = Vec::with_capacity(end - start);
            let done = face.guard(|| {
                let mut shaper = sys.shape.builder(face.font()).script(script).size(size).variations(face.variations(size)).build();
                shaper.add_str(&text[*start..end]);
                shaper.shape_with(|cluster| {
                    for g in cluster.glyphs {
                        glyphs.push(Glyph { id: g.id, x: x + g.x, y: -g.y, advance: g.advance, cluster: *start as u32 + cluster.source.start });
                        x += g.advance;
                    }
                });
            });
            if done.is_none() {
                sys.shape = ShapeContext::new();
                return None;
            }
            runs.push(Run { face: face.clone(), glyphs });
        }
        web.remember(text, spec.size, &runs);
        Some(runs)
    }

    pub fn width(&self, text: &str, spec: &Spec) -> f32 {
        self.shape(text, spec).iter().flat_map(|r| &r.glyphs).map(|g| g.advance).sum()
    }

    /// Kontur glifu z osią y skierowaną w górę, dla tekstu w SVG. Pusty, gdy glif jest obrazkiem.
    pub fn outline(&self, face: &Face, glyph: u16, size: f32) -> Vec<Command> {
        let size = size * face.tune.size;
        if face.hidden || size <= 0.0 {
            return Vec::new();
        }
        let sys = &mut *self.sys.borrow_mut();
        let path = face.guard(|| {
            let mut scaler = sys.scale.builder(face.font()).size(size).hint(false).variations(face.variations(size)).build();
            let Some(mut outline) = scaler.scale_outline(glyph) else { return Vec::new() };
            if face.fake_bold {
                outline.embolden(size / 48.0, size / 48.0);
            }
            if face.fake_italic {
                outline.transform(&slant());
            }
            outline.path().commands().collect()
        });
        path.unwrap_or_else(|| {
            sys.scale = ScaleContext::new();
            Vec::new()
        })
    }

    /// Obraz glifu. `sub` to przesunięcie w poziomie o ułamek piksela, które wygładza odstępy.
    pub fn rasterize(&self, face: &Face, glyph: u16, size: f32, sub: f32) -> Option<Bitmap> {
        /// Największy obraz jednego glifu w pikselach. Chroni pamięć przed fontem z olbrzymimi kształtami.
        const MAX_AREA: f32 = (64 << 20) as f32;
        let size = size * face.tune.size;
        if face.hidden || size <= 0.0 {
            return None;
        }
        let sys = &mut *self.sys.borrow_mut();
        let img = face.guard(|| {
            let mut scaler = sys.scale.builder(face.font()).size(size).hint(false).variations(face.variations(size)).build();
            let outline = scaler.scale_color_outline(glyph).or_else(|| scaler.scale_outline(glyph));
            if let Some(b) = outline.map(|o| o.bounds())
                && !(b.width() * b.height() < MAX_AREA)
            {
                return None;
            }
            let mut render = Render::new(&[Source::ColorOutline(0), Source::ColorBitmap(StrikeWith::BestFit), Source::Outline]);
            render.format(Format::Alpha).offset(Vector::new(sub, 0.0));
            if face.fake_bold {
                render.embolden(size / 48.0);
            }
            if face.fake_italic {
                render.transform(Some(slant()));
            }
            render.render(&mut scaler, glyph)
        });
        let Some(img) = img else {
            sys.scale = ScaleContext::new();
            return None;
        };
        let img = img?;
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

/// Pierwszy krój, który ma dany znak. Brakujące po drodze fonty strony zamawia.
fn face_for(c: char, faces: &[Candidate], web: &mut Web, sys: &mut System) -> Option<Rc<Face>> {
    let emoji = is_emoji(c);
    let mut hide = false;
    let mut found = None;
    for f in faces {
        // Emoji rysuje font systemowy, chyba że strona ma do nich własny.
        if emoji && f.rule.is_none() || !web.covers(f, c) {
            continue;
        }
        match &f.face {
            Some(f) if f.has(c) => {
                found = Some(f.clone());
                break;
            }
            None => hide |= f.rule.is_some_and(|r| web.request(r, sys)),
            _ => {}
        }
    }
    let found = found.or_else(|| sys.fallback(c, emoji)).or_else(|| faces.iter().find_map(|f| f.face.clone().filter(|f| !f.broken.get())))?;
    Some(if hide { web.hide(&found, sys) } else { found })
}

impl System {
    fn next_id(&mut self) -> u32 {
        self.last_id += 1;
        self.last_id
    }

    /// Jakikolwiek krój, gdy żaden nie pasuje.
    fn any(&mut self, spec: &Spec) -> Option<Rc<Face>> {
        let id = self.db.faces().next()?.id;
        self.load(id, spec)
    }

    /// Krój z `local()`, czyli po pełnej nazwie albo nazwie PostScript. `similar` dopuszcza zamienniki o tych samych
    /// wymiarach. Wolno je wziąć tylko wtedy, gdy strona nie podała własnego pliku.
    fn local(&mut self, name: &str, similar: bool) -> Option<fontdb::ID> {
        let key = (name.into(), similar);
        if let Some(id) = self.locals.get(&key) {
            return *id;
        }
        let id = self.find_local(name, similar);
        self.locals.insert(key, id);
        id
    }

    fn find_local(&self, name: &str, similar: bool) -> Option<fontdb::ID> {
        let plain = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
        let regular = |f: &&fontdb::FaceInfo| f.weight.0 == 400 && f.style == fontdb::Style::Normal && f.families.iter().any(|f| f.0.eq_ignore_ascii_case(name));
        let wanted = plain(name);
        let exact = self.db.faces().find(|f| plain(&f.post_script_name) == wanted).or_else(|| self.db.faces().find(regular));
        exact.map(|f| f.id).or_else(|| {
            let subs = SUBSTITUTES.iter().find(|s| similar && s.0.eq_ignore_ascii_case(name))?.1;
            subs.iter().find_map(|n| self.find_local(n, false))
        })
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
        let (weight, italic, index) = (info.weight.0, info.style != fontdb::Style::Normal, info.index as usize);
        // SAFETY: pliki fontów mapujemy tylko do odczytu. Zakładamy, że nikt ich nie skraca w trakcie pracy,
        // tak samo jak robią to inne przeglądarki i fontconfig.
        let (data, _) = unsafe { self.db.make_shared_face_data(id)? };
        let variable = FontRef::from_index((*data).as_ref(), index)?.variations().any(|v| v.tag() == swash::tag_from_bytes(b"wght"));
        let face = Face::open(data, index, spec, if variable { (1, 1000) } else { (weight, weight) }, italic)?;
        let key = (id, face.fake_bold, face.fake_italic, face.weight);
        if let Some(f) = self.by_id.get(&key) {
            return Some(f.clone());
        }
        let face = Rc::new(Face { id: self.next_id(), ..face });
        self.by_id.insert(key, face.clone());
        Some(face)
    }

    /// Krój z całego systemu, który ma dany znak.
    fn fallback(&mut self, c: char, emoji: bool) -> Option<Rc<Face>> {
        if let Some(f) = self.fallback.get(&(c, emoji)) {
            return f.clone();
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
        found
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
