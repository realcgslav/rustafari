//! Fonty: dobór kroju, shaping i rasteryzacja glifów.

mod alternate;
mod dirs;
mod emoji;
mod fallback;
mod hyphen;
mod limits;
mod paint;
mod upright;
mod web;
mod words;
mod woff;

pub use hyphen::hyphenate;
pub use words::words;
pub use web::{Display, Source as FontSource, Tune, WebFace};
pub use woff::decode as decode_font;

use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::HashMap,
    panic::{AssertUnwindSafe, catch_unwind},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};
use swash::{
    CacheKey, FontRef, Tag,
    scale::{Render, ScaleContext, Scaler, Source, StrikeWith, image::Content},
    shape::{Direction, ShapeContext},
    text::{
        Codepoint, Script,
        cluster::{CharCluster, Parser, Token},
    },
    zeno::{Format, PathData, Transform},
};
use alternate::Choice;
use fallback::Orders;
use web::{Candidate, Web};
pub use swash::zeno::{Command, Vector};

/// Zawartość pliku z fontem.
pub type Data = Arc<dyn AsRef<[u8]> + Send + Sync>;

/// Colours of glyphs for one family, or for all without a name: the number of the palette in the font
/// (-1 is the first one for light backgrounds and -2 for dark ones) and the entries replaced in it.
pub type Palette = (Option<Rc<str>>, i32, Vec<(u16, [u8; 4])>);

/// Latin letters with all their accents end before this character.
const EUROPEAN: usize = 0x250;

/// Krój z systemu (plik mapowany do pamięci, wspólny z innymi programami) albo ze strony.
#[derive(Clone)]
pub struct Face {
    data: Data,
    /// Numer kroju w pliku z kilkoma.
    index: usize,
    offset: u32,
    key: CacheKey,
    /// Pogrubienie i pochylenie dorabiane, gdy rodzina nie ma takiego kroju.
    fake_bold: bool,
    fake_italic: bool,
    /// Ustawienia osi fontu zmiennego.
    axes: Vec<(Tag, f32)>,
    /// Czy oś `opsz` ma podążać za wielkością pisma.
    optical: bool,
    /// Cechy OpenType z reguły `@font-face`.
    features: Vec<(Tag, u16)>,
    tune: Tune,
    /// Małe litery rysuje jako wielkie. Rozmiar zmniejsza `tune`.
    capitals: bool,
    /// Font pobrany z sieci.
    web: bool,
    /// The font can have glyphs in colours, which come from this palette.
    colored: bool,
    palette: Option<Palette>,
    /// Kolorowe glify mają części w kolorze tekstu.
    pub tinted: bool,
    /// Zajmuje miejsce, ale się nie rysuje.
    hidden: bool,
    /// Znaki stoją prosto w kolumnie pisma pionowego, a wiersz biegnie w dół.
    pub upright: bool,
    /// Ile szerokości zostaje ze znaków ściśniętych w jedno miejsce kolumny.
    narrow: f32,
    /// Uszkodzony font wywołał błąd w bibliotece. Odtąd udajemy, że nie ma żadnych znaków.
    broken: Rc<Cell<bool>>,
    /// Glyphs of the letters of European scripts, read from the font when first used.
    glyphs: OnceCell<Box<[Cell<Option<u16>>; EUROPEAN]>>,
    /// Ile trwało rysowanie wolnych glifów.
    spent: Rc<Cell<Duration>>,
    /// Wymiary w jednostkach fontu, odczytane przy pierwszym użyciu.
    units: OnceCell<Option<swash::Metrics>>,
    /// Features that choose one of several shapes, read when first used.
    alternates: OnceCell<Vec<(Tag, u16)>>,
    pub id: u32,
}

/// To, czym różnią się kroje otwarte z jednego pliku.
type Look = (bool, bool, bool, Vec<(Tag, u32)>);

/// Odmiany, które krój obejmuje, i czy jest pochyły. `None` to cały zakres osi fontu.
struct Range {
    weight: Option<(u16, u16)>,
    stretch: Option<(f32, f32)>,
    italic: bool,
}

/// Funkcje fontu, które OpenType włącza zawsze, a `swash` tylko w pismach łączonych. Na nich stoją ikony Material Icons.
const ALWAYS: [(Tag, u16); 2] = [(tag(b"rlig"), 1), (tag(b"rclt"), 1)];

impl Face {
    /// `range` opisuje krój, a `spec` to, czego chce strona.
    fn open(data: Data, index: usize, spec: &Spec, range: Range, web: bool) -> Option<Face> {
        let font = FontRef::from_index((*data).as_ref(), index)?;
        let mut applied = range.weight.map_or(400, |r| spec.weight.clamp(r.0, r.1.max(r.0)));
        let mut slanted = range.italic;
        let mut axes: Vec<(Tag, f32)> = Vec::new();
        let mut set = |tag: Tag, v: f32| {
            let a = font.variations().find(|a| a.tag() == tag)?;
            let v = v.max(a.min_value()).min(a.max_value());
            axes.retain(|a| a.0 != tag);
            axes.push((tag, v));
            Some(v)
        };
        if let Some(v) = set(tag(b"wght"), if range.weight.is_some() { applied } else { spec.weight } as f32) {
            applied = v as u16;
        }
        set(tag(b"wdth"), range.stretch.map_or(spec.stretch, |r| spec.stretch.max(r.0).min(r.1)));
        if spec.italic {
            slanted |= set(tag(b"ital"), 1.0).is_some() || set(tag(b"slnt"), -14.0).is_some();
        }
        for &(tag, v) in spec.variations {
            set(tag, v);
        }
        let (offset, key) = (font.offset, font.key);
        let (colored, tinted) = paint::kind(&font);
        Some(Face {
            // Oś `opsz` ustawiamy jak Chrome tylko w fontach ze stron.
            optical: web && spec.optical && !axes.iter().any(|a| a.0 == tag(b"opsz")),
            data,
            index,
            offset,
            key,
            fake_bold: spec.weight >= 600 && applied < 600 && spec.synthesis[0],
            fake_italic: spec.italic && !slanted && spec.synthesis[1],
            axes,
            features: Vec::new(),
            tune: Tune::default(),
            capitals: false,
            web,
            colored,
            palette: None,
            tinted,
            hidden: false,
            upright: false,
            narrow: 1.0,
            broken: Rc::default(),
            glyphs: OnceCell::new(),
            spent: Rc::default(),
            units: OnceCell::new(),
            alternates: OnceCell::new(),
            id: 0,
        })
    }

    fn look(&self) -> Look {
        (self.fake_bold, self.fake_italic, self.optical, self.axes.iter().map(|a| (a.0, a.1.to_bits())).collect())
    }

    /// Czy font ma cechę OpenType o tej nazwie.
    fn supports(&self, feature: Tag) -> bool {
        self.guard(|| self.font().features().any(|f| f.tag() == feature)) == Some(true)
    }

    /// Wysokość znaku, który stoi prosto w kolumnie, i odległość od jej góry do linii bazowej znaku.
    /// Font bez wymiarów pionowych dostaje takie jak w Chromium.
    fn standing(&self, font: &swash::GlyphMetrics, glyph: u16, size: f32) -> (f32, f32) {
        if font.has_vertical_metrics() {
            return (font.advance_height(glyph), font.vertical_origin(glyph));
        }
        self.metrics(size / self.tune.size).map_or((size, size), |m| (m.ascent + m.descent, m.ascent))
    }

    /// Width of a character, or its height when it stands in a column.
    fn advance(&self, c: char, size: f32, stands: bool) -> Option<f32> {
        self.guard(|| {
            let font = self.font();
            let coords: Vec<_> = font.variations().normalized_coords(self.variations(size)).collect();
            let (glyph, size) = (font.charmap().map(c), size * self.tune.size);
            let m = font.glyph_metrics(&coords).scale(size);
            if stands { self.standing(&m, glyph, size).0 } else { m.advance_width(glyph) }
        })
    }

    /// One dimension of the font relative to its size: x-height, cap height, width of `0`, width or height of `水`.
    fn proportion(&self, dimension: u8) -> f32 {
        // Large enough for rounded values not to matter.
        const EM: f32 = 1000.0;
        let of = |c: char, stands: bool| if self.has(c) { self.advance(c, EM, stands) } else { None };
        let size = match dimension {
            0 => self.metrics(EM).map(|m| m.x_height),
            1 => self.metrics(EM).map(|m| m.cap_height),
            2 => of('0', false),
            3 => of('水', false).or(Some(EM)),
            _ => of('水', true).or(Some(EM)),
        };
        size.filter(|s| *s > 0.0).unwrap_or(EM / 2.0) / (EM * self.tune.size.max(1e-3))
    }

    /// Odległość od początku znaku w kolumnie do jego linii bazowej.
    pub fn standing_base(&self, glyph: u16, size: f32) -> f32 {
        let scaled = size * self.tune.size;
        self.guard(|| self.standing(&self.font().glyph_metrics(&[]).scale(scaled), glyph, scaled).1).unwrap_or(size)
    }

    /// Dane fontu pobranego przez stronę. Znikają razem z nią.
    pub fn web_data(&self) -> Option<&Data> {
        self.web.then_some(&self.data)
    }

    /// Nazwa PostScript z pliku fontu.
    pub fn name(&self) -> Option<String> {
        self.guard(|| Some(self.font().localized_strings().find_by_id(swash::StringId::PostScript, None)?.to_string())).flatten()
    }

    /// O ile wymiary odmiany różnią się od kroju podstawowego. `swash` myli w tabeli MVAR kolejność indeksów.
    fn varied(&self) -> Option<Metrics> {
        use skrifa::{MetadataProvider, instance::{LocationRef, Size}};
        let (font, place) = self.place()?;
        let (new, old) = (font.metrics(Size::unscaled(), &place), font.metrics(Size::unscaled(), LocationRef::default()));
        let diff = |f: fn(&skrifa::metrics::Metrics) -> f32| f(&new) - f(&old);
        Some(Metrics {
            ascent: diff(|m| m.ascent),
            descent: -diff(|m| m.descent),
            line_gap: diff(|m| m.leading),
            x_height: diff(|m| m.x_height.unwrap_or(0.0)),
            cap_height: diff(|m| m.cap_height.unwrap_or(0.0)),
            underline_offset: diff(|m| m.underline.map_or(0.0, |u| u.offset)),
            underline_size: diff(|m| m.underline.map_or(0.0, |u| u.thickness)),
        })
    }

    /// Wysokość litery w jednostkach fontu, zmierzona na jej kształcie.
    fn tall(&self, letter: char) -> Option<f32> {
        use skrifa::{MetadataProvider, instance::Size};
        let (font, place) = self.place()?;
        Some(font.glyph_metrics(Size::unscaled(), &place).bounds(font.charmap().map(letter)?)?.y_max)
    }

    pub fn metrics(&self, size: f32) -> Option<Metrics> {
        let units = (*self.units.get_or_init(|| {
            self.guard(|| {
                let mut m = self.font().metrics(&[]);
                if let Some(d) = (!self.axes.is_empty()).then(|| self.varied()).flatten() {
                    m.ascent += d.ascent;
                    m.descent += d.descent;
                    m.leading += d.line_gap;
                    m.x_height += d.x_height;
                    m.cap_height += d.cap_height;
                    m.underline_offset += d.underline_offset;
                    m.stroke_size += d.underline_size;
                }
                // Starsze fonty nie podają tych wysokości. Chrome mierzy wtedy litery.
                for (v, letter) in [(&mut m.x_height, 'x'), (&mut m.cap_height, 'H')] {
                    if *v <= 0.0 {
                        *v = self.tall(letter).unwrap_or(0.0);
                    }
                }
                m
            })
        }))?;
        let (tune, size) = (self.tune, size * self.tune.size);
        let m = units.scale(size);
        let pick = |own: Option<f32>, m: f32| own.map_or(m, |v| v * size);
        // Chrome zaokrągla te wartości, więc linie trafiają w całe piksele.
        Some(Metrics {
            ascent: pick(tune.ascent, m.ascent).round(),
            descent: pick(tune.descent, m.descent).round(),
            line_gap: pick(tune.line_gap, m.leading).round(),
            x_height: m.x_height,
            cap_height: m.cap_height,
            underline_offset: m.underline_offset,
            underline_size: m.stroke_size,
        })
    }

    fn font(&self) -> FontRef<'_> {
        FontRef { data: (*self.data).as_ref(), offset: self.offset, key: self.key }
    }

    /// Fonty bez osi `opsz` ją pomijają.
    fn variations(&self, size: f32) -> impl Iterator<Item = (Tag, f32)> + Clone {
        self.axes.iter().copied().chain(self.optical.then(|| (tag(b"opsz"), size)))
    }

    fn scaler<'a>(&'a self, context: &'a mut ScaleContext, size: f32) -> Scaler<'a> {
        // `variations` ustawia tylko podane osie, a reszta zostaje po poprzednim foncie, np. pochylenie.
        let clean = context.builder(self.font()).normalized_coords(std::iter::empty::<i16>());
        clean.size(size).hint(false).variations(self.variations(size)).build()
    }

    fn has(&self, c: char) -> bool {
        !self.broken.get() && self.guard(|| self.glyph(c, || self.font().charmap()) != 0) == Some(true)
    }

    fn glyph<'a>(&self, c: char, map: impl FnOnce() -> swash::Charmap<'a>) -> u16 {
        let Some(known) = self.glyphs.get_or_init(|| Box::new([const { Cell::new(None) }; EUROPEAN])).get(c as usize) else { return glyph(&map(), c) };
        known.get().unwrap_or_else(|| {
            let id = glyph(&map(), c);
            known.set(Some(id));
            id
        })
    }

    /// Whether the font draws something in place of a missing character.
    fn boxed(&self, sys: &mut System) -> bool {
        self.draw(|| self.scaler(&mut sys.scale, 16.0).scale_outline(0)).flatten().is_some_and(|o| o.bounds().width() > 0.0)
    }

    /// The letter and the marks which stand in for a character the font lacks, such as `s` and an accent for `ś`.
    fn parts(&self, c: char) -> Option<impl Iterator<Item = char> + Clone + use<>> {
        let parts = Some(c).filter(|&c| c >= '\u{C0}')?.decompose();
        (parts.chars().len() > 1 && parts.chars().iter().all(|&c| self.has(c))).then_some(parts)
    }

    /// Whether the font can draw the character together with the marks that join it. A letter with marks and its
    /// composed form are the same to shaping, so either is enough.
    fn composes(&self, c: char, marks: &str) -> bool {
        let base = self.has(c) || self.parts(c).is_some();
        base && marks.chars().all(|m| ignorable(m) || self.has(m) || char::compose(c, m).is_some_and(|c| self.has(c)))
    }

    /// Font z sieci to wrogie dane. Panika w bibliotece ma wyłączyć font, a nie przeglądarkę.
    fn guard<T>(&self, f: impl FnOnce() -> T) -> Option<T> {
        if !self.web {
            return Some(f());
        }
        catch_unwind(AssertUnwindSafe(f)).inspect_err(|_| self.broken.set(true)).ok()
    }

    /// Jak `guard`, ale wyłącza też font, którego kształty celowo rysują się bardzo długo. Zwykły glif
    /// potrzebuje mikrosekund, więc font nie traci na tym, że komputer jest zajęty.
    fn draw<T>(&self, f: impl FnOnce() -> Option<T>) -> Option<Option<T>> {
        const SLOW: Duration = Duration::from_millis(5);
        const LIMIT: Duration = Duration::from_millis(500);
        if self.broken.get() {
            return Some(None);
        }
        let start = Instant::now();
        let out = self.guard(f);
        let time = start.elapsed();
        if self.web && time > SLOW {
            self.spent.set(self.spent.get() + time);
            self.broken.set(self.broken.get() || self.spent.get() > LIMIT);
        }
        out
    }
}

/// Rozmiar, od którego liczą się szerokości znaków. Chromium ucina go do 0,01 px, a FreeType do 1/64 px,
/// i od tych ułamków zależy, czy słowo zmieści się w wierszu.
fn advance_size(size: f32) -> f32 {
    (((size * 100.0).floor() / 100.0 * 64.0).floor() / 64.0).max(1e-3)
}

const fn tag(name: &[u8; 4]) -> Tag {
    swash::tag_from_bytes(name)
}

/// Odwraca kolejność klastrów fragmentu, który kończy się w `end`. Litera i jej znaki trzymają się razem.
fn backwards(glyphs: &[Glyph], mut end: f32) -> Vec<Glyph> {
    let width = |g: &[Glyph]| g.iter().map(|g| g.advance).sum::<f32>();
    let mut pen = end - width(glyphs);
    let mut out = Vec::with_capacity(glyphs.len());
    for part in glyphs.chunk_by(|a, b| a.cluster == b.cluster).rev() {
        end -= width(part);
        out.extend(part.iter().map(|g| Glyph { x: g.x + pen - end, ..*g }));
        pen += width(part);
    }
    out
}

/// Jak znaki stoją w wierszu.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Stance {
    /// Wzdłuż wiersza, jak w zwykłym piśmie poziomym. Tak samo wygląda wiersz położony w całości na boku.
    #[default]
    Along,
    /// W kolumnie: pisma wschodnioazjatyckie prosto, a pozostałe na boku.
    Mixed,
    /// W kolumnie, wszystkie prosto.
    Upright,
}

/// Opis fontu z CSS.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Spec<'a> {
    pub families: &'a [Box<str>],
    pub size: f32,
    pub weight: u16,
    pub italic: bool,
    /// Język tekstu. Wpływa na wybór kroju zapasowego. Pusty oznacza nieznany.
    pub lang: &'a str,
    /// Szerokość kroju w procentach.
    pub stretch: f32,
    /// Cechy OpenType. Przy powtórzeniach wygrywa ostatnia.
    pub features: &'a [(Tag, u16)],
    /// Osie fontu zmiennego z `font-variation-settings`.
    pub variations: &'a [(Tag, f32)],
    /// Cechy z `font-variant-caps`. Gdy font nie ma którejś, kapitaliki dorabiamy.
    pub caps: &'a [(Tag, u16)],
    pub optical: bool,
    /// `font-size-adjust`: what to keep constant (see `Face::proportion`) and its size relative to the font size.
    /// No size means the size it has in the primary font.
    pub adjust: Option<(u8, Option<f32>)>,
    /// What `font-palette` means for each family. The first match wins.
    pub palettes: &'a [Palette],
    /// Czy wolno dorobić pogrubienie, pochylenie i kapitaliki, gdy font ich nie ma.
    pub synthesis: [bool; 3],
    /// Czy pismo biegnie od prawej. Glify wychodzą i tak od lewej do prawej, więc numery klastrów maleją.
    pub rtl: bool,
    pub stance: Stance,
}

impl Default for Spec<'_> {
    fn default() -> Self {
        Spec {
            families: &[],
            size: 16.0,
            weight: 400,
            italic: false,
            lang: "",
            stretch: 100.0,
            features: &[],
            variations: &[],
            caps: &[],
            optical: true,
            adjust: None,
            palettes: &[],
            synthesis: [true; 3],
            rtl: false,
            stance: Stance::Along,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub ascent: f32,
    pub descent: f32,
    pub line_gap: f32,
    pub x_height: f32,
    pub cap_height: f32,
    pub underline_offset: f32,
    pub underline_size: f32,
}

impl Metrics {
    /// Linią bazową kolumny ze znakami stojącymi prosto jest jej środek.
    pub fn standing_in(self, stance: Stance) -> Metrics {
        let half = (self.ascent + self.descent) / 2.0;
        if stance == Stance::Along { self } else { Metrics { ascent: half, descent: half, ..self } }
    }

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
    /// One byte of coverage or four bytes of RGBA per pixel, with colours not multiplied by alpha.
    pub color: bool,
    pub data: Vec<u8>,
}

/// Część wspólna całego procesu.
struct System {
    db: fontdb::Database,
    last_id: u32,
    by_id: HashMap<(fontdb::ID, Look), Rc<Face>>,
    orders: Orders,
    /// Znalezione kroje zapasowe: znak, numer kolejności z `orders`, grubość, pochylenie i szerokość.
    fallback: HashMap<(char, usize, u16, bool, u32), Option<fontdb::ID>>,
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
        let dirs = if cfg!(target_os = "linux") { dirs::listed() } else { vec![] };
        dirs.iter().for_each(|d| db.load_fonts_dir(d));
        if db.is_empty() {
            db.load_system_fonts();
        }
        let sys = System { db, last_id: 0, by_id: HashMap::new(), orders: Orders::default(), fallback: HashMap::new(), locals: HashMap::new(), shape: ShapeContext::new(), scale: ScaleContext::new() };
        Fonts { sys: Rc::new(RefCell::new(sys)), web: RefCell::default() }
    }

    /// Dokłada krój do systemowych, na przykład Ahem w testach zgodności. Wołać przed pierwszym układaniem tekstu.
    pub fn install(&self, data: Vec<u8>) {
        self.sys.borrow_mut().db.load_font_data(data);
    }

    /// The file with the first of these families the system has, or with a family of the same widths, and the number of the face in it.
    pub fn file(&self, families: &[&str], weight: u16, italic: bool) -> Option<(Vec<u8>, u32)> {
        let (sys, spec) = (self.sys.borrow(), Spec { weight, italic, ..Spec::default() });
        let id = families.iter().find_map(|f| sys.family_id(f, &spec))?;
        sys.db.with_face_data(id, |data, index| (data.to_vec(), index))
    }

    /// Osobny zestaw dla nowej strony.
    pub fn for_page(&self) -> Self {
        Fonts { sys: self.sys.clone(), web: RefCell::default() }
    }

    /// Ustawia reguły `@font-face` strony. Pobrane już fonty zostają.
    /// Zmienia się razem z fontami strony.
    pub fn version(&self) -> u32 {
        self.web.borrow().version
    }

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
        let m = m.unwrap_or(Metrics { ascent: s * 0.8, descent: s * 0.2, line_gap: 0.0, x_height: s * 0.5, cap_height: s * 0.7, underline_offset: -s * 0.1, underline_size: s * 0.05 });
        m.standing_in(spec.stance)
    }

    /// Ile ramka em, wysoka na rozmiar fontu, sięga nad i pod linię bazową. Od niej odmierzają się dopiski ruby.
    pub fn em_box(&self, spec: &Spec) -> (f32, f32) {
        if spec.stance != Stance::Along {
            return (spec.size / 2.0, spec.size / 2.0);
        }
        let m = self.metrics(spec);
        let face = self.web.borrow_mut().primary(spec, &mut self.sys.borrow_mut());
        let typo = face.and_then(|f| f.guard(|| {
            let table = f.font().table(swash::tag_from_bytes(b"OS/2"))?;
            let at = |i: usize| Some(i16::from_be_bytes([*table.get(i)?, *table.get(i + 1)?]) as f32);
            Some((at(68)?, -at(70)?)).filter(|t| t.0 + t.1 > 0.0)
        }).flatten());
        let (up, down) = typo.unwrap_or((m.ascent, m.descent));
        let up = (spec.size * up / (up + down)).round();
        (up, spec.size - up)
    }

    /// Szerokość znaku w podstawowym kroju. `None`, gdy krój go nie ma.
    pub fn advance(&self, c: char, spec: &Spec) -> Option<f32> {
        let face = self.web.borrow_mut().primary(spec, &mut self.sys.borrow_mut()).filter(|f| f.has(c))?;
        face.advance(c, spec.size, spec.stance == Stance::Upright || spec.stance == Stance::Mixed && upright::stands(c, || true))
    }

    /// Średnia szerokość znaku i szerokość największego znaku. Z nich Chrome liczy rozmiar pól formularza,
    /// a średnią zaokrągla w górę, gdy bliżej jej do większej liczby.
    pub fn typical_width(&self, spec: &Spec) -> (f32, f32) {
        let face = self.web.borrow_mut().primary(spec, &mut self.sys.borrow_mut());
        let measured = face.and_then(|f| {
            f.guard(|| {
                let (font, size) = (f.font(), spec.size * f.tune.size);
                let m = font.metrics(&[]);
                let head = font.table(tag(b"head"))?;
                let edge = |at: usize| Some(i16::from_be_bytes([*head.get(at)?, *head.get(at + 1)?]) as f32);
                let em = size / m.units_per_em as f32;
                Some((m.average_width * em, ((edge(40)? - edge(36)?) * em).round()))
            })?
        });
        let (average, widest) = measured.filter(|m| m.0 > 0.0).unwrap_or((spec.size * 0.5, 0.0));
        (average.max(average.round()), widest)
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
        // Czy ostatni znak należy do emoji i czy łącznik każe dokleić do niego następny.
        let (mut emoji, mut joined) = (false, false);
        // Kroje zapasowe użyte dotąd w tym samym piśmie mają pierwszeństwo przed szukaniem kolejnych.
        let (mut used, mut current): (Vec<Rc<Face>>, _) = (Vec::new(), Script::Common);
        let mut fallback = false;
        // Które znaki mają być kapitalikami: małe litery i czy także pozostałe.
        let caps = |names: [&[u8; 4]; 3]| spec.synthesis[2] && spec.caps.iter().any(|f| names.iter().any(|n| f.0 == tag(n)));
        let small = (caps([b"smcp", b"pcap", b"smcp"]), caps([b"c2sc", b"c2pc", b"unic"]));
        for (i, c) in text.char_indices() {
            let script = c.script();
            // Znaki łączące i selektory wariantów muszą zostać w kroju poprzedzającego je znaku.
            if script == Script::Inherited || ignorable(c) || joined && c.is_extended_pictographic() {
                joined = emoji && c == '\u{200D}';
                if !spans.is_empty() {
                    continue;
                }
            }
            joined = false;
            let after = &text[i + c.len_utf8()..];
            emoji = emoji::starts(c, after);
            let marks = &after[..after.find(|c: char| c.script() != Script::Inherited).unwrap_or(after.len())];
            let neutral = matches!(script, Script::Common | Script::Inherited | Script::Unknown);
            if !neutral && std::mem::replace(&mut current, script) != script {
                used.clear();
            }
            let Some(mut face) = face_for(c, marks, emoji, &faces, &mut used, spec, web, sys) else { continue };
            fallback |= !used.is_empty();
            if if c.is_lowercase() { small.0 } else { small.1 } && !spec.caps.iter().all(|f| face.supports(f.0)) {
                face = web.small(&face, sys);
            }
            if spec.stance == Stance::Upright || spec.stance == Stance::Mixed && upright::stands(c, || face.supports(tag(b"vert"))) {
                face = web.upright(&face, 1.0, sys);
            }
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
            let i = if spec.rtl { spans.len() - 1 - i } else { i };
            let (start, face, script) = &spans[i];
            let end = spans.get(i + 1).map_or(text.len(), |s| s.0);
            let script = if *script == Script::Common { Script::Latin } else { *script };
            let size = advance_size(spec.size * face.tune.size);
            let mut glyphs = Vec::new();
            // Znak na boku ma środek na środku kolumny, więc jego linia bazowa leży obok.
            let aside = spec.stance != Stance::Along && !face.upright;
            let beside = if aside { face.metrics(spec.size).map_or(0.0, |m| (m.ascent - m.descent) / 2.0) } else { 0.0 };
            let column: &[(Tag, u16)] = if face.upright { &[(tag(b"vert"), 1), (tag(b"kern"), 0)] } else { &[] };
            let own = face.features.iter().chain(if face.capitals { &[] } else { spec.caps }).chain(spec.features).chain(column).copied();
            let from = x;
            let mut attempt = |script, shape: &mut ShapeContext| {
                (x, glyphs) = (from, Vec::with_capacity(end - start));
                let choice = own.clone().next().and_then(|_| Choice::new(face, own.clone()));
                let mut shaper = shape.builder(face.font()).script(script).direction(if spec.rtl { Direction::RightToLeft } else { Direction::LeftToRight }).size(size).variations(face.variations(size)).features(ALWAYS.into_iter().chain(own.clone()).chain(choice.iter().flat_map(Choice::done))).build();
                let map = face.font().charmap();
                // Krój jest już wybrany, a selektor emoji tylko psułby ligatury, np. w `1️⃣`.
                let chars = text[*start..end].char_indices().filter(|c| c.1 != '\u{FE0F}');
                // Tabulator nie ma glifu, a układ i tak nada mu własną szerokość.
                let chars = chars.map(|(i, c)| (i, if c == '\t' { ' ' } else { c }));
                let chars = chars.map(|(i, c)| (i, if spec.rtl { c.mirror().unwrap_or(c) } else { c }));
                let chars = chars.flat_map(|(i, c)| {
                    let upper = face.capitals.then(|| c.to_uppercase());
                    let parts = if upper.is_none() && face.glyph(c, || map) == 0 { face.parts(c) } else { None };
                    let same = (upper.is_none() && parts.is_none()).then_some(c);
                    upper.into_iter().flatten().chain(parts.into_iter().flatten()).chain(same).map(move |ch| Token { ch, offset: i as u32, len: c.len_utf8() as u8, info: ch.properties().into(), data: 0 })
                });
                let mut parser = Parser::new(script, chars);
                let mut cluster = CharCluster::new();
                while parser.next(&mut cluster) {
                    cluster.map(|c| choice.as_ref().map_or_else(|| face.glyph(c, || map), |k| k.glyph(face.glyph(c, || map))));
                    shaper.add_cluster(&cluster);
                }
                shaper.shape_with(|cluster| {
                    let at = start + cluster.source.start as usize;
                    // Odstęp złożony ze zwykłej spacji ma własną szerokość.
                    let blank = text[at..].chars().next().filter(|&c| !c.is_ascii() && map.map(c) == 0).and_then(|c| blank(c, |c| face.font().glyph_metrics(&[]).scale(size).advance_width(map.map(c)), size));
                    if face.upright {
                        // Znaki łączące trzymają się litery, a dalej przesuwa się tylko cały klaster.
                        let m = face.font().glyph_metrics(&[]).scale(size);
                        let Some(base) = cluster.glyphs.first() else { return };
                        let (height, drop) = face.standing(&m, base.id, size);
                        let height = blank.unwrap_or(height);
                        let half = m.advance_width(base.id) / 2.0;
                        let mut across = 0.0;
                        for (i, g) in cluster.glyphs.iter().enumerate() {
                            let own = face.standing(&m, g.id, size).1;
                            glyphs.push(Glyph { id: g.id, x: x + drop - own - g.y, y: half - across - g.x, advance: if i + 1 == cluster.glyphs.len() { height } else { 0.0 }, cluster: at as u32 });
                            across += g.advance;
                        }
                        x += height;
                        return;
                    }
                    // What isn't meant to be seen stays hidden, even if the font draws it.
                    // The box in place of an ideograph is as wide as the ideograph.
                    let boxed = cluster.glyphs.iter().any(|g| g.id == 0) && text[at..].starts_with(broad);
                    // It may also hang on a letter or a space, as a mark does.
                    let source = &text[at..start + cluster.source.end as usize];
                    let draws = |id: u16, unseen: bool| source.chars().any(|c| ignorable(c) == unseen && map.map(c) == id);
                    let hidden = |id: u16| !source.is_ascii() && draws(id, true) && !draws(id, false);
                    for g in cluster.glyphs {
                        if hidden(g.id) {
                            glyphs.push(Glyph { id: u16::MAX, x, y: beside, advance: 0.0, cluster: at as u32 });
                            continue;
                        }
                        let advance = blank.unwrap_or(if g.id == 0 && boxed { size } else { g.advance });
                        glyphs.push(Glyph { id: g.id, x: x + g.x, y: beside - g.y, advance, cluster: at as u32 });
                        x += advance;
                    }
                });
            };
            // The library loses count in some words of Hindi and its relatives, with sound fonts too. Without the rules of
            // the script such a word can still be read.
            if ![script, Script::Latin].into_iter().any(|script| {
                catch_unwind(AssertUnwindSafe(|| attempt(script, &mut sys.shape))).inspect_err(|_| sys.shape = ShapeContext::new()).is_ok()
            }) {
                face.broken.set(true);
                return None;
            }
            if spec.rtl {
                glyphs = backwards(&glyphs, x);
            }
            runs.push(Run { face: face.clone(), glyphs });
        }
        web.remember(text, spec, &runs, fallback);
        Some(runs)
    }

    /// Składa krótki tekst poziomo w jednym miejscu kolumny (`text-combine-upright`). Za długi ściska.
    pub fn combine(&self, text: &str, spec: &Spec) -> Vec<Run> {
        let along = Spec { stance: Stance::Along, ..*spec };
        let mut runs = self.shape(text, &along);
        let (em, m) = (spec.size, self.metrics(&along));
        let wide: f32 = runs.iter().flat_map(|r| &r.glyphs).map(|g| g.advance).sum();
        // Jak w Chromium: tekst szerszy o najwyżej jedną dziesiątą zostaje taki, jaki jest.
        let narrow = if wide > em * 1.1 { em / wide } else { 1.0 };
        let centre = (m.ascent - m.descent) / 2.0;
        let shift = if spec.stance == Stance::Along { -centre } else { 0.0 };
        for r in &mut runs {
            for g in &mut r.glyphs {
                let (x, y) = (g.x * narrow, g.y);
                (g.x, g.y) = (em / 2.0 + centre + y - r.face.standing_base(g.id, em), wide * narrow / 2.0 - x + shift);
                g.advance = 0.0;
            }
            r.face = self.web.borrow_mut().upright(&r.face, narrow, &mut self.sys.borrow_mut());
        }
        // Pusty znak na początku wyznacza miejsce całości.
        if let Some(r) = runs.first_mut() {
            r.glyphs.insert(0, Glyph { id: u16::MAX, x: 0.0, y: 0.0, advance: em, cluster: 0 });
        }
        runs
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
        let path = face.draw(|| {
            if paint::has(face, glyph) {
                return None;
            }
            let mut scaler = face.scaler(&mut sys.scale, size);
            let mut outline = scaler.scale_outline(glyph)?;
            if face.fake_bold {
                outline.embolden(size / 48.0, size / 48.0);
            }
            if face.fake_italic {
                outline.transform(&slant());
            }
            Some(outline.path().commands().collect())
        });
        if path.is_none() {
            sys.scale = ScaleContext::new();
        }
        path.flatten().unwrap_or_default()
    }

    /// Points which span the outline of a glyph, with the y axis upwards.
    pub fn points(&self, face: &Face, glyph: u16, size: f32) -> Vec<[f32; 2]> {
        let ends = self.outline(face, glyph, size).into_iter().filter_map(|c| match c {
            Command::MoveTo(p) | Command::LineTo(p) | Command::QuadTo(_, p) | Command::CurveTo(_, _, p) => Some([p.x, p.y]),
            Command::Close => None,
        });
        ends.collect()
    }

    /// Obraz glifu. `ink` to kolor tekstu, potrzebny tylko krojom z `tinted`. `sub` to przesunięcie w poziomie o ułamek piksela, które wygładza odstępy.
    pub fn rasterize(&self, face: &Face, glyph: u16, size: f32, sub: f32, ink: [u8; 3]) -> Option<Bitmap> {
        /// Największy obraz jednego glifu w pikselach. Chroni pamięć przed fontem z olbrzymimi kształtami.
        const MAX_AREA: f32 = (64 << 20) as f32;
        let size = size * face.tune.size;
        if face.hidden || size <= 0.0 {
            return None;
        }
        let slant = if face.fake_italic { slant() } else { Transform::IDENTITY };
        let slant = slant.then(&Transform::scale(face.narrow, 1.0));
        if face.colored {
            let of = |v: f32| v * size / face.units_per_em();
            let base = skrifa::color::Transform { xx: of(slant.xx), yx: of(slant.xy), xy: of(slant.yx), yy: of(slant.yy), dx: sub, dy: 0.0 };
            if let Some(b) = face.draw(|| paint::render(face, glyph, base, ink)).flatten() {
                return Some(b);
            }
        }
        let sys = &mut *self.sys.borrow_mut();
        let img = face.draw(|| {
            let mut scaler = face.scaler(&mut sys.scale, size);
            let outline = scaler.scale_outline(glyph);
            if let Some([x0, y0, x1, y1]) = outline.as_ref().filter(|_| !face.fake_italic && !face.fake_bold).and_then(|o| block(o, size)) {
                return Some(Ok([x0 * face.narrow, y0, x1 * face.narrow, y1]));
            }
            if let Some(b) = outline.map(|o| o.bounds())
                && !(b.width() * b.height() < MAX_AREA)
            {
                return None;
            }
            let mut render = Render::new(&[Source::ColorBitmap(StrikeWith::BestFit), Source::Outline]);
            render.format(Format::Alpha).offset(Vector::new(sub, 0.0));
            if face.fake_bold {
                render.embolden(size / 48.0);
            }
            if face.fake_italic || face.narrow != 1.0 {
                render.transform(Some(slant));
            }
            render.render(&mut scaler, glyph).map(Err)
        });
        let Some(img) = img else {
            sys.scale = ScaleContext::new();
            return None;
        };
        let img = match img? {
            Ok([x0, y0, x1, y1]) => return Some(solid([x0 + sub, y0, x1 + sub, y1])),
            Err(img) => img,
        };
        let p = img.placement;
        Some(Bitmap { left: p.left, top: p.top, width: p.width, height: p.height, color: img.content == Content::Color, data: img.data })
    }
}

/// Znak, który jest pełnym klockiem szerokości pisma, np. `█` albo litera fontu Ahem. Góra i dół trafiają na całe piksele,
/// żeby klocki w sąsiednich wierszach stykały się bez szwu, tak jak po hintingu w Chrome.
fn block(outline: &swash::scale::outline::Outline, size: f32) -> Option<[f32; 4]> {
    let points = outline.points();
    let b = outline.bounds();
    let corner = |p: &swash::zeno::Point| (p.x == b.min.x || p.x == b.max.x) && (p.y == b.min.y || p.y == b.max.y);
    let whole = b.width() >= size * 0.9 && b.height() >= size * 0.15 && b.width() < 4096.0 && b.height() < 4096.0;
    (whole && matches!(points.len(), 4 | 5) && points.iter().all(corner) && outline.verbs().iter().all(|v| !matches!(v, swash::zeno::Verb::QuadTo | swash::zeno::Verb::CurveTo)))
        .then(|| [b.min.x, b.min.y.round(), b.max.x, b.max.y.round()])
}

/// Obraz prostokąta o całkowitej górze i dole, z osią y w górę.
fn solid([x0, y0, x1, y1]: [f32; 4]) -> Bitmap {
    let (left, right) = (x0.floor(), x1.ceil());
    let row: Vec<u8> = (left as i32..right as i32).map(|x| ((x1.min(x as f32 + 1.0) - x0.max(x as f32)).clamp(0.0, 1.0) * 255.0).round() as u8).collect();
    let height = (y1 - y0).max(1.0) as usize;
    Bitmap { left: left as i32, top: y1 as i32, width: row.len() as u32, height: height as u32, color: false, data: row.repeat(height) }
}

/// Pochylenie dorabiane krojom bez kursywy.
fn slant() -> Transform {
    Transform::skew(swash::zeno::Angle::from_degrees(14.0), swash::zeno::Angle::ZERO)
}

/// Szerokość odstępu, którego nie ma w foncie. `width` podaje szerokość innego znaku.
fn blank(c: char, width: impl Fn(char) -> f32, em: f32) -> Option<f32> {
    Some(match c {
        '\u{A0}' => width(' '),
        '\u{2000}' | '\u{2002}' => em / 2.0,
        '\u{2001}' | '\u{2003}' | '\u{3000}' => em,
        '\u{2004}' => em / 3.0,
        '\u{2005}' => em / 4.0,
        '\u{2006}' => em / 6.0,
        '\u{2007}' => width('0'),
        '\u{2008}' => width('.'),
        '\u{2009}' => em / 5.0,
        '\u{200A}' => em / 10.0,
        '\u{202F}' => width(' ') / 2.0,
        '\u{205F}' => em * 4.0 / 18.0,
        _ => return None,
    })
}

/// Glif znaku. Brakujący odstęp i dywiz zastępujemy zwykłymi, jak HarfBuzz, zamiast szukać innego kroju.
fn glyph(map: &swash::Charmap, c: char) -> u16 {
    match map.map(c) {
        // Control characters show up as an empty box, whatever the font has for them.
        _ if c.is_control() && !matches!(c, '\t' | '\n' | '\r' | '\x0C') => 0,
        0 if c == '\u{2011}' => map.map('\u{2010}'),
        0 if blank(c, |_| 0.0, 0.0).is_some() => map.map(' '),
        g => g,
    }
}

/// Whether the character has an East Asian width of F, W or H and isn't Hangul.
pub fn broad(c: char) -> bool {
    matches!(c as u32, 0x2329 | 0x232A | 0x2E80..=0x303E | 0x3041..=0x312F | 0x3190..=0x31FF | 0x3220..=0x325F | 0x3280..=0x4DBF | 0x4E00..=0xA4CF
        | 0xF900..=0xFAFF | 0xFE10..=0xFE19 | 0xFE30..=0xFE6F | 0xFF01..=0xFF9F | 0xFFE0..=0xFFEE | 0x16FE0..=0x18DFF | 0x1B000..=0x1B2FF | 0x20000..=0x3FFFD)
}

/// Whether the letter belongs to a script whose letters join.
pub fn cursive(c: char) -> bool {
    c >= '\u{600}' && c.script().is_joined()
}

/// Znaki, które się nie rysują, np. miękki dywiz. Brak ich w foncie nie jest powodem do szukania innego.
pub fn ignorable(c: char) -> bool {
    matches!(c as u32, 0xAD | 0x34F | 0x61C | 0x115F..=0x1160 | 0x17B4..=0x17B5 | 0x180B..=0x180F | 0x200B..=0x200F | 0x202A..=0x202E
        | 0x2060..=0x206F | 0x3164 | 0xFE00..=0xFE0F | 0xFEFF | 0xFFA0 | 0xE0000..=0xE0FFF)
}

/// Pierwszy krój, który ma dany znak razem ze znakami łączącymi `marks`. Brakujące po drodze fonty strony zamawia.
#[allow(clippy::too_many_arguments)]
fn face_for(c: char, marks: &str, emoji: bool, faces: &[Candidate], used: &mut Vec<Rc<Face>>, spec: &Spec, web: &mut Web, sys: &mut System) -> Option<Rc<Face>> {
    let mut hide = false;
    let mut found = None;
    for f in faces {
        // Emoji rysuje font systemowy, chyba że strona ma do nich własny.
        if emoji && f.rule.is_none() || !web.covers(f, c) {
            continue;
        }
        match &f.face {
            Some(f) if f.composes(c, marks) => {
                found = Some(f.clone());
                break;
            }
            None => hide |= f.rule.is_some_and(|r| web.request(r, sys)),
            _ => {}
        }
    }
    let found = found
        .or_else(|| if emoji { sys.family("emoji", &Spec::default()).filter(|f| f.has(c)).map(|f| web.adjusted(f, sys)) } else { None })
        .or_else(|| used.iter().find(|f| f.composes(c, marks)).cloned())
        .or_else(|| {
            let f = [c].into_iter().chain(marks.chars()).find_map(|m| sys.fallback(m, spec).filter(|f| f.composes(c, marks))).map(|f| web.adjusted(f, sys))?;
            used.push(f.clone());
            Some(f)
        })
        // Żaden krój nie ma całości, więc ważniejsza jest litera niż znaki nad nią.
        .or_else(|| faces.iter().filter(|f| web.covers(f, c)).find_map(|f| f.face.clone().filter(|f| f.composes(c, ""))))
        .or_else(|| sys.fallback(c, spec).map(|f| web.adjusted(f, sys)))
        .or_else(|| {
            // Nobody has the character, so an empty box stands for it. Some fonts leave that box blank.
            let first = faces.iter().find_map(|f| f.face.clone().filter(|f| !f.broken.get()));
            let private = matches!(c as u32, 0xE000..=0xF8FF | 0xF0000..);
            if private || ignorable(c) || matches!(c, '\t' | '\n' | '\r' | '\x0C') || first.as_ref().is_some_and(|f| f.boxed(sys)) {
                return first;
            }
            let other = faces.iter().filter_map(|f| f.face.clone()).find(|f| f.boxed(sys));
            other.or_else(|| sys.family("sans-serif", spec).filter(|f| f.boxed(sys))).or_else(|| sys.family("monospace", spec).filter(|f| f.boxed(sys))).or(first)
        })?;
    Some(if hide { web.hide(&found, sys) } else { found })
}

/// Najbliższa z dziewięciu nazwanych szerokości, którymi opisane są fonty systemu.
fn stretch_class(percent: f32) -> fontdb::Stretch {
    use fontdb::Stretch::*;
    let named = [
        (56.0, UltraCondensed), (69.0, ExtraCondensed), (81.0, Condensed), (94.0, SemiCondensed), (106.0, Normal), (119.0, SemiExpanded), (137.0, Expanded),
        (175.0, ExtraExpanded),
    ];
    named.iter().find(|n| percent < n.0).map_or(UltraExpanded, |n| n.1)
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
        self.load(self.family_id(name, spec)?, spec)
    }

    fn family_id(&self, name: &str, spec: &Spec) -> Option<fontdb::ID> {
        let lower = name.to_ascii_lowercase();
        let lower = GENERIC.iter().find(|g| g.0 == lower).map_or(lower.as_str(), |g| g.1);
        let subs = SUBSTITUTES.iter().find(|s| s.0 == lower).map_or(&[][..], |s| s.1);
        [name].into_iter().chain(subs.iter().copied()).find_map(|n| self.query(n, spec))
    }

    fn query(&self, family: &str, spec: &Spec) -> Option<fontdb::ID> {
        // Nazwy rodzin w CSS nie rozróżniają wielkości liter, a w bazie tak.
        let exact = self.db.faces().flat_map(|f| &f.families).find(|f| f.0.eq_ignore_ascii_case(family))?.0.as_str();
        self.db.query(&fontdb::Query {
            families: &[fontdb::Family::Name(exact)],
            weight: fontdb::Weight(spec.weight),
            stretch: stretch_class(spec.stretch),
            style: if spec.italic { fontdb::Style::Italic } else { fontdb::Style::Normal },
        })
    }

    fn load(&mut self, id: fontdb::ID, spec: &Spec) -> Option<Rc<Face>> {
        let info = self.db.face(id)?;
        let (weight, italic, index) = (info.weight.0, info.style != fontdb::Style::Normal, info.index as usize);
        // SAFETY: pliki fontów mapujemy tylko do odczytu. Zakładamy, że nikt ich nie skraca w trakcie pracy,
        // tak samo jak robią to inne przeglądarki i fontconfig.
        let (data, _) = unsafe { self.db.make_shared_face_data(id)? };
        let variable = FontRef::from_index((*data).as_ref(), index)?.variations().any(|v| v.tag() == tag(b"wght"));
        let range = Range { weight: (!variable).then_some((weight, weight)), stretch: None, italic };
        let face = Face::open(data, index, spec, range, false)?;
        let key = (id, face.look());
        if let Some(f) = self.by_id.get(&key) {
            return Some(f.clone());
        }
        let face = Rc::new(Face { id: self.next_id(), ..face });
        self.by_id.insert(key, face.clone());
        Some(face)
    }

    /// Czy krój ma znak. Plik zostaje zmapowany, bo brakującego znaku szukamy w nich wszystkich, i to dla każdego znaku osobno.
    fn covers(&mut self, id: fontdb::ID, c: char) -> bool {
        // SAFETY: jak w `load`.
        let Some((data, index)) = (unsafe { self.db.make_shared_face_data(id) }) else { return false };
        FontRef::from_index((*data).as_ref(), index as usize).is_some_and(|f| f.charmap().map(c) != 0)
    }

    /// Krój spoza listy strony, który ma dany znak. Kolejność szukania podaje system.
    fn fallback(&mut self, c: char, spec: &Spec) -> Option<Rc<Face>> {
        if c.is_control() || ignorable(c) {
            return None;
        }
        let (order, list) = self.orders.get(spec.lang, &self.db);
        let key = (c, order, spec.weight, spec.italic, spec.stretch.to_bits());
        let found = self.fallback.get(&key).copied().unwrap_or_else(|| {
            let id = self.find_fallback(c, spec, &list);
            self.fallback.insert(key, id);
            id
        });
        self.load(found?, spec)
    }

    fn find_fallback(&mut self, c: char, spec: &Spec, list: &[fontdb::ID]) -> Option<fontdb::ID> {
        // Gdy brakuje znaku tylko w pogrubieniu albo kursywie, wystarczy pochylić zwykły krój tej samej rodziny.
        if (spec.weight >= 600 || spec.italic) && let Some(family) = spec.families.first() {
            let plain = self.family_id(family, &Spec { weight: 400, italic: false, ..*spec });
            if let Some(id) = plain.filter(|&id| self.covers(id, c)) {
                return Some(id);
            }
        }
        let id = *list.iter().find(|&&id| self.covers(id, c))?;
        // System nie zna żądanej grubości ani pochylenia, więc szukamy takiej odmiany w tej samej rodzinie.
        let family = self.db.face(id)?.families.first()?.0.clone();
        let styled = self.query(&family, spec).filter(|&s| s != id && self.covers(s, c));
        Some(styled.unwrap_or(id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sklada_mierzy_i_rysuje() {
        let fonts = Fonts::system();
        let fam: Vec<Box<str>> = vec!["Arial".into()];
        let spec = Spec { families: &fam, size: 16.0, weight: 400, italic: false, ..Spec::default() };
        // Wzorzec: Arial ma szerokość „M” równą 1706/2048 em, a „i” 455/2048 em.
        assert!((fonts.width("M", &spec) - 16.0 * 1706.0 / 2048.0).abs() < 0.05);
        assert!((fonts.width("iii", &spec) - 48.0 * 455.0 / 2048.0).abs() < 0.05);
        let m = fonts.metrics(&spec);
        assert_eq!((m.ascent, m.descent), (14.0, 3.0));
        // Jednostka `ch` to szerokość zera, a `水` w Arialu nie ma.
        assert!((fonts.advance('0', &spec).unwrap() - 16.0 * 1139.0 / 2048.0).abs() < 0.01);
        assert_eq!(fonts.advance('水', &spec), None);

        let runs = fonts.shape("Zażółć 😀 gęślą", &spec);
        assert!(runs.len() >= 3, "emoji ma osobny krój");
        assert!(runs.iter().flat_map(|r| &r.glyphs).all(|g| g.id != 0), "żaden znak nie może być pusty");
        let g = runs[0].glyphs[0];
        let b = fonts.rasterize(&runs[0].face, g.id, 16.0, 0.0, [0; 3]).unwrap();
        assert!(!b.color && b.height >= 11 && b.data.iter().any(|&p| p > 200));
        let e = &runs[1];
        assert!(fonts.rasterize(&e.face, e.glyphs[0].id, 16.0, 0.0, [0; 3]).unwrap().color);
    }

    #[test]
    fn pogrubienie_zmienia_kroj() {
        let fonts = Fonts::system();
        let w = |weight| fonts.width("Przeglądarka", &Spec { families: &["sans-serif".into()], size: 20.0, weight, italic: false, ..Spec::default() });
        assert!(w(700) > w(400));
    }

    /// Fragmenty tekstu i to, czy złożył je krój podstawowy.
    fn split(fonts: &Fonts, text: &str, spec: &Spec) -> Vec<(usize, bool)> {
        let main = fonts.shape("a", spec)[0].face.id;
        fonts.shape(text, spec).iter().map(|r| (r.glyphs.len(), r.face.id == main)).collect()
    }

    #[test]
    fn emoji_symbole_i_odstepy() {
        let fonts = Fonts::system();
        let fam: Vec<Box<str>> = vec!["Arial".into()];
        let spec = Spec { families: &fam, size: 100.0, ..Spec::default() };
        // Klawisz, flaga i rodzina to po jednym rysunku. Sama cyfra zostaje w kroju tekstu.
        assert_eq!(split(&fonts, "1️⃣", &spec), [(1, false)]);
        assert_eq!(split(&fonts, "a1 🇵🇱 👨\u{200D}👩\u{200D}👧", &spec), [(3, true), (1, false), (1, true), (1, false)]);
        // Spacja między emoji należy do kroju podstawowego, a symbol bez selektora nie jest kolorowy.
        assert_eq!(split(&fonts, "😀 ♥", &spec), [(1, false), (2, true)]);
        // Odstępy, których nie ma w foncie, składają się ze zwykłej spacji.
        for (c, em) in [('\u{3000}', 100.0), ('\u{2003}', 100.0), ('\u{2002}', 50.0)] {
            assert!((fonts.width(&c.to_string(), &spec) - em).abs() < 0.1, "{:x}", c as u32);
        }
        assert_eq!(fonts.width("\u{2007}", &spec), fonts.width("0", &spec));
        // Miękki dywiz nie szuka innego kroju.
        assert!(split(&fonts, "a\u{AD}b", &spec).iter().all(|r| r.1));
    }

    #[test]
    fn kroj_zapasowy() {
        let fonts = Fonts::system();
        let fam: Vec<Box<str>> = vec!["Arial".into()];
        let spec = Spec { families: &fam, ..Spec::default() };
        // Znaku U+10FFFF nie ma żaden krój, a w wyniku nadal coś jest.
        assert_eq!(fonts.shape("\u{10FFFF}", &spec).len(), 1);
        // Znaki łączące zostają przy literze, także gdy krój podstawowy ich nie zna.
        assert_eq!(fonts.shape("ą̊̃", &spec).len(), 1);
        // Zapamiętany wynik zależy od języka i grubości.
        let bold = Spec { weight: 700, ..spec };
        for text in ["አማርኛ", "ไทย"] {
            let (a, b) = (fonts.shape(text, &spec), fonts.shape(text, &bold));
            assert_ne!(a[0].face.id, b[0].face.id);
            let other = fonts.shape(text, &Spec { lang: "am", ..spec });
            assert!(other.iter().flat_map(|r| &r.glyphs).all(|g| g.id != 0) || a.iter().flat_map(|r| &r.glyphs).any(|g| g.id == 0));
        }
    }

    #[test]
    fn cechy_i_kapitaliki() {
        let fonts = Fonts::system();
        let fam: Vec<Box<str>> = vec!["Arial".into()];
        let spec = Spec { families: &fam, size: 100.0, ..Spec::default() };
        let width = |text: &str, spec: &Spec| fonts.width(text, spec);
        // Bez kerningu „AV” jest szersze, a zapamiętane słowo z kerningiem nie może tu trafić.
        let kern = [(tag(b"kern"), 0)];
        assert!(width("AV", &spec) < width("AV", &Spec { features: &kern, ..spec }));
        // Arial nie ma kapitalików, więc mała litera to pomniejszona wielka.
        let caps = [(tag(b"smcp"), 1)];
        let small = Spec { caps: &caps, ..spec };
        assert!((width("m", &small) - width("M", &spec) * 0.7).abs() < 0.1);
        assert_eq!(width("M", &small), width("M", &spec));
        assert_eq!(width("ß", &small), width("ss", &small), "wielkie ß to SS");
        assert_eq!(width("m", &Spec { synthesis: [true, true, false], ..small }), width("m", &spec));
    }
}
