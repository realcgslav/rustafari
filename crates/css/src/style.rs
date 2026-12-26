//! Właściwości CSS. Tekst deklaracji zamieniamy wprost na wartość końcową w `Style`.

use crate::{
    anchor,
    counter::Numbering,
    color::{self, Color, Method, Paint, Raw, Space},
    figure,
    font::{self, Feature, FontPalette, Tag},
    gaps::{self, Beside, Cut, Inset, Run},
    lexer::Token,
    mix::{Mix, Mixer},
    offset::{OffsetPath, Reach, Turn},
    timeline::{Axis, Edge, Insets, Line},
    timing::{self, Easing},
    values::{Cur, Len, Units},
};
use rf_dom::FastMap;
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    rc::Rc,
};

/// Lista, która zwykle jest pusta i wtedy nic nie alokuje.
pub type List<T> = Option<Rc<[T]>>;

fn list<T>(v: Vec<T>) -> List<T> {
    (!v.is_empty()).then(|| v.into())
}

/// Wyliczenie razem z nazwami CSS swoich wariantów.
macro_rules! keywords {
    ($($name:ident { $($variant:ident = $css:literal),* $(,)? })*) => {$(
        #[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
        pub enum $name { $($variant),* }
        impl $name {
            pub const TABLE: &'static [(&'static str, $name)] = &[$(($css, $name::$variant)),*];
        }
    )*};
}

keywords! {
    Display {
        None = "none", Contents = "contents", Block = "block", Inline = "inline", InlineBlock = "inline-block",
        FlowRoot = "flow-root", Flex = "flex", InlineFlex = "inline-flex", Grid = "grid", InlineGrid = "inline-grid",
        GridLanes = "grid-lanes", InlineGridLanes = "inline-grid-lanes",
        OldBox = "-webkit-box", InlineOldBox = "-webkit-inline-box",
        Table = "table", InlineTable = "inline-table", Row = "table-row", RowGroup = "table-row-group",
        HeaderGroup = "table-header-group", FooterGroup = "table-footer-group", Cell = "table-cell",
        Column = "table-column", ColumnGroup = "table-column-group", Caption = "table-caption", ListItem = "list-item",
        Ruby = "ruby", RubyText = "ruby-text",
    }
    Direction { Normal = "normal", Reverse = "reverse", Alternate = "alternate", AlternateReverse = "alternate-reverse" }
    FillMode { None = "none", Forwards = "forwards", Backwards = "backwards", Both = "both" }
    // Jak wartość animacji łączy się z tą, która jest pod nią.
    Stacking { Replace = "replace", Add = "add", Accumulate = "accumulate" }
    Position { Static = "static", Relative = "relative", Absolute = "absolute", Fixed = "fixed", Sticky = "sticky" }
    Float { None = "none", Left = "left", Right = "right" }
    Clear { None = "none", Left = "left", Right = "right", Both = "both" }
    TextEdge { Text = "text", Ideographic = "ideographic", Ink = "ideographic-ink", Cap = "cap", Ex = "ex", Alphabetic = "alphabetic" }
    TextTrim { None = "none", Start = "trim-start", End = "trim-end", Both = "trim-both" }
    Continue { Normal = "normal", Collapse = "collapse", Discard = "discard", Legacy = "-webkit-legacy" }
    Overflow { Visible = "visible", Hidden = "hidden", Clip = "clip", Scroll = "scroll", Auto = "auto" }
    TextAlign { Start = "start", End = "end", Left = "left", Right = "right", Center = "center", Justify = "justify", WebkitCenter = "-webkit-center" }
    TextJustify { Auto = "auto", None = "none", InterWord = "inter-word", InterCharacter = "inter-character" }
    Case { Keep = "none", Upper = "uppercase", Lower = "lowercase", Capital = "capitalize" }
    Hyphens { Manual = "manual", None = "none", Auto = "auto" }
    WhiteSpace { Normal = "normal", Nowrap = "nowrap", Pre = "pre", PreWrap = "pre-wrap", PreLine = "pre-line", BreakSpaces = "break-spaces" }
    WordBreak { Normal = "normal", BreakAll = "break-all", KeepAll = "keep-all", Manual = "manual", BreakWord = "break-word" }
    EmphasisShape { Dot = "dot", Circle = "circle", DoubleCircle = "double-circle", Triangle = "triangle", Sesame = "sesame" }
    LineBreak { Auto = "auto", Loose = "loose", Normal = "normal", Strict = "strict", Anywhere = "anywhere" }
    OverflowWrap { Normal = "normal", BreakWord = "break-word", Anywhere = "anywhere" }
    BorderStyle {
        None = "none", Hidden = "hidden", Solid = "solid", Dashed = "dashed", Dotted = "dotted", Double = "double",
        Groove = "groove", Ridge = "ridge", Inset = "inset", Outset = "outset",
    }
    ListStyle {
        None = "none", Disc = "disc", Circle = "circle", Square = "square", Decimal = "decimal",
        Open = "disclosure-open", Closed = "disclosure-closed",
    }
    TransformBox { View = "view-box", Fill = "fill-box", Stroke = "stroke-box", Content = "content-box", Border = "border-box" }
    ContainerType { Normal = "normal", InlineSize = "inline-size", Size = "size" }
    FlexDirection { Row = "row", RowReverse = "row-reverse", Column = "column", ColumnReverse = "column-reverse" }
    FlexWrap { Nowrap = "nowrap", Wrap = "wrap", WrapReverse = "wrap-reverse" }
    Align {
        Normal = "normal", Auto = "auto", Stretch = "stretch", Start = "start", End = "end", Center = "center",
        FlexStart = "flex-start", FlexEnd = "flex-end", SelfStart = "self-start", SelfEnd = "self-end",
        Left = "left", Right = "right", Baseline = "baseline", LastBaseline = "-rf-last-baseline",
        SafeCenter = "-rf-safe-center", SafeEnd = "-rf-safe-end", SafeFlexStart = "-rf-safe-flex-start", SafeFlexEnd = "-rf-safe-flex-end", UnsafeCenter = "-rf-unsafe-center", UnsafeEnd = "-rf-unsafe-end", FlowStart = "flow-start", FlowEnd = "flow-end", Between = "space-between", Around = "space-around",
        Evenly = "space-evenly", AnchorCenter = "anchor-center",
    }
    // Linia pod, nad lub przez tekst.
    LineStyle { Solid = "solid", Double = "double", Dotted = "dotted", Dashed = "dashed", Wavy = "wavy" }
    UnicodeBidi {
        Normal = "normal", Embed = "embed", Isolate = "isolate", Override = "bidi-override",
        IsolateOverride = "isolate-override", Plaintext = "plaintext",
    }
    // Jak dobierać miejsca łamania wierszy.
    WrapStyle { Auto = "auto", Balance = "balance", Pretty = "pretty", Stable = "stable" }
    WritingMode {
        Horizontal = "horizontal-tb", VerticalRl = "vertical-rl", VerticalLr = "vertical-lr", SidewaysRl = "sideways-rl", SidewaysLr = "sideways-lr",
    }
    TextOrientation { Mixed = "mixed", Upright = "upright", Sideways = "sideways" }
    LineCap { Butt = "butt", Round = "round", Square = "square" }
    LineJoin { Miter = "miter", Round = "round", Bevel = "bevel" }
    // What of a shape answers the pointer. Boxes know only `none` and the rest.
    Pointing {
        Auto = "auto", None = "none", Bounds = "bounding-box", VisiblePainted = "visiblepainted", VisibleFill = "visiblefill", VisibleStroke = "visiblestroke", Visible = "visible",
        Painted = "painted", Fill = "fill", Stroke = "stroke", All = "all",
    }
    TextAnchor { Start = "start", Middle = "middle", End = "end" }
    // Jak warstwa maski łączy się z warstwami pod nią.
    Composite { Add = "add", Subtract = "subtract", Intersect = "intersect", Exclude = "exclude" }
    // Podział między kolumny i strony. `region` traktujemy jak nieznane słowo.
    Break {
        Auto = "auto", Avoid = "avoid", AvoidPage = "avoid-page", AvoidColumn = "avoid-column", Always = "always", All = "all",
        Column = "column", Page = "page", Left = "left", Right = "right", Recto = "recto", Verso = "verso",
    }
    Rendering { Auto = "auto", Smooth = "smooth", Best = "high-quality", Crisp = "crisp-edges", Pixelated = "pixelated", Speed = "optimizespeed", Quality = "optimizequality", Contrast = "-webkit-optimize-contrast" }
    ObjectFit { Fill = "fill", Contain = "contain", Cover = "cover", None = "none", ScaleDown = "scale-down" }
    Attach { Scroll = "scroll", Fixed = "fixed", Local = "local" }
    Repeat { Repeat = "repeat", No = "no-repeat", Space = "space", Round = "round" }
    Spread { Stretch = "stretch", Repeat = "repeat", Round = "round", Space = "space" }
    Blend {
        Normal = "normal", Multiply = "multiply", Screen = "screen", Overlay = "overlay", Darken = "darken", Lighten = "lighten",
        ColorDodge = "color-dodge", ColorBurn = "color-burn", HardLight = "hard-light", SoftLight = "soft-light",
        Difference = "difference", Exclusion = "exclusion", Hue = "hue", Saturation = "saturation", Color = "color",
        Luminosity = "luminosity", PlusLighter = "plus-lighter",
    }
    // `Half` leży w połowie ramki i mają go tylko figury.
    BgBox { Border = "border-box", Padding = "padding-box", Content = "content-box", Text = "text", Half = "half-border-box", Area = "border-area", AreaText = "border-area text" }
    // Boxes of `clip-path` and masks. `Fill`, `Stroke` and `View` differ from the rest only in SVG, `Half` lies in the middle of the border.
    RefBox {
        Border = "border-box", Padding = "padding-box", Content = "content-box", Margin = "margin-box",
        Fill = "fill-box", Stroke = "stroke-box", View = "view-box",
        Half = "half-border-box",
    }
    Cursor {
        Auto = "auto", Default = "default", Pointer = "pointer", Text = "text", Wait = "wait", Help = "help", Move = "move",
        NotAllowed = "not-allowed", Grab = "grab", Grabbing = "grabbing", Crosshair = "crosshair", ColResize = "col-resize",
        RowResize = "row-resize", EwResize = "ew-resize", NsResize = "ns-resize", ZoomIn = "zoom-in", ZoomOut = "zoom-out",
        None = "none", Progress = "progress",
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum LineHeight {
    Normal,
    Number(f32),
    Px(f32),
}

#[derive(Clone, PartialEq, Debug)]
pub enum Size {
    Auto,
    Len(Len),
    MinContent,
    MaxContent,
    FitContent,
    /// Całe miejsce w kontenerze, razem z marginesami.
    Stretch,
    /// Tylko w `flex-basis`: rozmiar treści niezależnie od `width` i `height`.
    Content,
}

/// `contain-intrinsic-width` i `-height`: rozmiar treści, której rozmiar odcięto.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Hint {
    pub auto: bool,
    pub size: Option<f32>,
}

/// Proporcje z `aspect-ratio`. Z `auto` pierwszeństwo mają naturalne proporcje obrazu.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Ratio {
    pub size: (f32, f32),
    pub auto: bool,
}

impl Ratio {
    /// Szerokość podzielona przez wysokość. Zero po którejś stronie wyłącza proporcje.
    pub fn value(self) -> Option<f32> {
        let (w, h) = self.size;
        Some(w / h).filter(|r| w > 0.0 && h > 0.0 && r.is_finite() && *r > 0.0)
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum VAlign {
    Baseline,
    Sub,
    Super,
    TextTop,
    TextBottom,
    Middle,
    Top,
    Bottom,
    Len(Len),
}

#[derive(Clone, PartialEq, Debug)]
pub struct Shadow {
    pub x: f32,
    pub y: f32,
    pub blur: f32,
    pub spread: f32,
    pub color: Paint,
    pub inset: bool,
}

#[derive(Clone, PartialEq, Debug)]
pub enum GradientKind {
    /// Kąt w stopniach.
    Linear(f32),
    /// Kierunek do narożnika: znaki osi x i y.
    Corner(f32, f32),
    Radial { circle: bool, size: RadialSize, at: (Len, Len) },
    Conic { from: f32, at: (Len, Len) },
}

#[derive(Clone, PartialEq, Debug)]
pub enum RadialSize {
    ClosestSide,
    FarthestSide,
    ClosestCorner,
    FarthestCorner,
    Len(Len, Len),
}

#[derive(Clone, PartialEq, Debug)]
pub struct Gradient {
    pub kind: GradientKind,
    /// Kolory, a między nimi podpowiedzi, czyli samo położenie środka przejścia.
    pub stops: Vec<(Option<Paint>, Option<Len>)>,
    pub repeating: bool,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Image {
    None,
    Url(Rc<str>),
    Gradient(Rc<Gradient>),
}

keywords! {
    Tint {
        Brightness = "brightness",
        Contrast = "contrast",
        Grayscale = "grayscale",
        HueRotate = "hue-rotate",
        Invert = "invert",
        Opacity = "opacity",
        Saturate = "saturate",
        Sepia = "sepia",
    }
}

/// Krok z `filter` i `backdrop-filter`.
#[derive(Clone, PartialEq, Debug)]
pub enum Filter {
    /// Zmiana kolorów o podanej sile, a dla `hue-rotate` o podany kąt.
    Tint(Tint, f32),
    /// Odchylenie standardowe rozmycia w pikselach.
    Blur(f32),
    Shadow(Shadow),
    /// Adres elementu `<filter>`. `Arc`, bo filtry trafiają do poleceń, które wykonuje kilka wątków.
    Url(std::sync::Arc<str>),
}

#[derive(Clone, PartialEq, Debug)]
pub enum ClipPath {
    /// Identyfikator `<clipPath>`.
    Url(Rc<str>),
    /// Figura i pudełko, od którego liczą się jej wymiary. Bez figury przycina samo pudełko.
    Shape(Option<Figure>, RefBox),
}

/// Kształt, który tekst omija wokół elementu pływającego.
#[derive(Clone, PartialEq, Debug)]
pub enum Outside {
    /// Figura i jej pudełko, gdzie `None` to pudełko z marginesami. Bez figury liczy się samo pudełko.
    Shape(Option<Figure>, Option<BgBox>),
    Image(Image),
}

#[derive(Clone, PartialEq, Debug)]
pub enum Figure {
    /// Odsunięcia od góry, prawej, dołu i lewej oraz promienie rogów od lewego górnego.
    Inset([Len; 4], [(Len, Len); 4]),
    /// Promienie i środek. Koło ma `true` i liczy się z pierwszego promienia.
    Ellipse { circle: bool, rx: Radius, ry: Radius, at: (Len, Len) },
    Polygon { even_odd: bool, points: Rc<[(Len, Len)]> },
    /// `path()`, a z `css` funkcja `shape()`.
    Path { css: bool, even_odd: bool, steps: Rc<[figure::Step]> },
}

#[derive(Clone, PartialEq, Debug)]
pub enum Radius {
    Closest,
    Farthest,
    Len(Len),
}

/// Obraz rozpięty na ramce. Boki są w kolejności góra, prawo, dół, lewo.
#[derive(Clone, PartialEq, Debug)]
pub struct BorderImage {
    pub source: Image,
    /// Cięcie obrazu w jego pikselach albo procentach.
    pub slice: [Len; 4],
    pub fill: bool,
    pub width: [EdgeWidth; 4],
    pub outset: [EdgeWidth; 4],
    pub repeat: (Spread, Spread),
}

#[derive(Clone, PartialEq, Debug)]
pub enum EdgeWidth {
    /// Naturalny rozmiar kawałka obrazu.
    Auto,
    /// Wielokrotność szerokości ramki.
    Times(f32),
    Len(Len),
}

impl BorderImage {
    /// Initial values of `mask-border`: a mask has no border of its own to measure by.
    pub fn mask() -> BorderImage {
        BorderImage { slice: std::array::from_fn(|_| Len::ZERO), width: std::array::from_fn(|_| EdgeWidth::Auto), ..BorderImage::default() }
    }
}

impl Default for BorderImage {
    fn default() -> Self {
        let times = |n: f32| std::array::from_fn(|_| EdgeWidth::Times(n));
        let slice = std::array::from_fn(|_| Len::pct(1.0));
        BorderImage { source: Image::None, slice, fill: false, width: times(1.0), outset: times(0.0), repeat: (Spread::Stretch, Spread::Stretch) }
    }
}

/// Wypełnienie albo obrys w SVG.
#[derive(Clone, PartialEq, Debug)]
pub enum Fill {
    None,
    Paint(Paint),
    /// Identyfikator gradientu lub wzoru i kolor na wypadek, gdyby go nie było.
    Url(Rc<str>, Option<Paint>),
}

#[derive(Clone, PartialEq, Debug)]
pub enum BgSize {
    Cover,
    Contain,
    Size(Size, Size),
}

/// Skąd liczy się położenie podkreślenia.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnderlineAt {
    Auto,
    Font,
    Under,
}

/// Które odstępy omija linia z `text-decoration`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkipSpaces {
    /// Na początku i na końcu wiersza.
    Edges(bool, bool),
    All,
}

/// Izolacja z `contain`: czy jest jakakolwiek i czego dotyczy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Contain {
    pub any: bool,
    pub layout: bool,
    pub paint: bool,
    pub size: bool,
    pub inline: bool,
    /// Liczniki i cudzysłowy zmieniane w środku nie działają na zewnątrz.
    pub style: bool,
    /// Treść pominięta przez `content-visibility: hidden`.
    pub skip: bool,
}

impl Contain {
    pub const NONE: Contain = Contain { any: false, layout: false, paint: false, size: false, inline: false, style: false, skip: false };

    /// Obie izolacje naraz.
    pub fn with(self, o: Contain) -> Contain {
        Contain {
            any: self.any || o.any,
            layout: self.layout || o.layout,
            paint: self.paint || o.paint,
            size: self.size || o.size,
            inline: self.inline || o.inline,
            style: self.style || o.style,
            skip: self.skip || o.skip,
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum Transform {
    Translate(Len, Len, f32),
    Scale([f32; 3]),
    /// Oś i kąt w stopniach.
    Rotate([f32; 3], f32),
    /// Kąty w poziomie i w pionie. `skewX()` nie podaje drugiego, a `skewY()` pierwszego.
    Skew([Option<f32>; 2]),
    Perspective(Option<f32>),
    Matrix([f32; 6]),
    /// Macierz 4×4 kolumnami.
    Space(Rc<[f32; 16]>),
    /// Stan między dwiema listami różnych kroków. Macierze da się wymieszać dopiero wtedy, gdy znamy rozmiar pudełka.
    Mix(Rc<(Vec<Transform>, Vec<Transform>, f32)>),
}

#[derive(Clone, PartialEq, Debug)]
pub enum Track {
    Size(Size),
    Fr(f32),
    MinMax(Size, Box<Track>),
    FitContent(Len),
}

/// Kawałek listy ścieżek siatki. `repeat()` z podaną liczbą jest już rozwinięte.
#[derive(Clone, PartialEq, Debug)]
pub enum Part {
    /// Nazwy linii. W `subgrid` każdy nawias, także pusty, to osobna linia.
    Names(Vec<Rc<str>>),
    Track(Track),
    /// `repeat(auto-fill | auto-fit, ...)`. Prawda oznacza `auto-fit`.
    Auto(bool, Vec<Part>),
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Tracks {
    pub parts: Vec<Part>,
    pub subgrid: bool,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub enum GridLine {
    #[default]
    Auto,
    Line(i32),
    /// Rozpiętość liczona w ścieżkach albo w liniach o podanej nazwie.
    Span(u32, Option<Rc<str>>),
    /// Obszar lub linia o tej nazwie. Z liczbą to zawsze kolejna linia.
    Named(Rc<str>, Option<i32>),
}

/// Ułożenie `grid-lanes`: wymuszona oś ścieżek (prawda to wiersze), kierunek układania i kolejność ścieżek.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Lanes {
    pub rows: Option<bool>,
    pub fill_reverse: bool,
    pub track_reverse: bool,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Content {
    Text(Rc<str>),
    Attr(Rc<str>),
    Url(Rc<str>),
    /// Nazwa licznika i postać liczby. Z separatorem wypisuje wszystkie poziomy zagnieżdżenia.
    Counter(Rc<str>, Option<Rc<str>>, Numbering),
    /// `none`: pseudoelement nie powstaje, a punkt listy nie ma znacznika.
    None,
    OpenQuote,
    CloseQuote,
    /// Zmienia poziom cytatu bez wypisywania znaku.
    SkipQuote { open: bool },
}

/// Grubość linii pod tekstem.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Thickness {
    Auto,
    Font,
    Px(f32),
}

/// Linie dekoracji tekstu jako maska bitowa.
/// Znak wyróżnienia nad literami.
#[derive(Clone, PartialEq, Debug)]
pub enum Emphasis {
    None,
    /// Bez kształtu zależy on od kierunku pisma.
    Shape { open: bool, shape: Option<EmphasisShape> },
    Text(Rc<str>),
}

pub mod decoration {
    pub const UNDERLINE: u8 = 1;
    pub const OVERLINE: u8 = 2;
    pub const LINE_THROUGH: u8 = 4;
}

pub type Vars = Rc<Layer>;

/// Zmienne `--nazwa`: własne elementu, a reszta we wspólnym zestawie rodzica.
/// Kopia wszystkich zmiennych w każdym elemencie zajmowała na dużych stronach dziesiątki megabajtów.
/// Thanks to `Eq` an `Rc` doesn't look at the values when both pointers are the same.
#[derive(Default, Debug)]
pub struct Layer {
    /// A hash of this layer and those under it, because comparing thousands of variables for every element takes too long.
    mark: u64,
    depth: u8,
    parent: Option<Vars>,
    /// `None` zasłania wartość rodzica.
    own: FastMap<Box<str>, Option<Rc<str>>>,
}

impl PartialEq for Layer {
    fn eq(&self, o: &Layer) -> bool {
        (self.mark, self.depth, self.own.len()) == (o.mark, o.depth, o.own.len())
    }
}

impl Eq for Layer {}

/// The value of a variable among those that children inherit and those that they don't.
pub(crate) fn var<'a>(vars: &'a Vars, own: Option<&'a Vars>, name: &str) -> Option<&'a Rc<str>> {
    own.and_then(|v| v.find(name)).map_or_else(|| vars.get(name), Option::as_ref)
}

impl Layer {
    pub(crate) fn new(own: FastMap<Box<str>, Option<Rc<str>>>, parent: Option<Vars>) -> Vars {
        let hash = |v: &dyn Fn(&mut DefaultHasher)| {
            let mut h = DefaultHasher::new();
            v(&mut h);
            h.finish()
        };
        // The order in the map means nothing, so the sum of the entries mustn't depend on it.
        let sum = own.iter().fold(0u64, |sum, e| sum.wrapping_add(hash(&|h| e.hash(h))));
        let mark = hash(&|h| (sum, parent.as_ref().map(|p| p.mark)).hash(h));
        Rc::new(Layer { mark, depth: parent.as_ref().map_or(0, |p| p.depth + 1), parent, own })
    }

    pub fn get(&self, name: &str) -> Option<&Rc<str>> {
        self.find(name)?.as_ref()
    }

    /// `Some(None)` is a variable set to nothing.
    fn find(&self, name: &str) -> Option<&Option<Rc<str>>> {
        std::iter::successors(Some(self), |l| l.parent.as_deref()).find_map(|l| l.own.get(name))
    }

    /// Zestaw dziecka. Zmienne o wartości takiej jak u rodzica nie zajmują miejsca.
    pub fn extend(parent: &Vars, own: impl Iterator<Item = (Box<str>, Option<Rc<str>>)>) -> Vars {
        let mut own: FastMap<_, _> = own.filter(|(n, v)| parent.get(n) != v.as_ref()).collect();
        if own.is_empty() {
            return parent.clone();
        }
        // Krótki łańcuch oznacza szybkie szukanie, więc co kilka poziomów zaczynamy od nowa.
        if parent.depth < 8 {
            return Layer::new(own, Some(parent.clone()));
        }
        // Duży zestaw, np. tysiąc kolorów z korzenia strony, zostaje wspólny: łączymy tylko warstwy leżące przed nim.
        let mut rest = Some(parent);
        while let Some(l) = rest.filter(|l| l.own.len() <= 4 * own.len().max(8) || l.depth >= 32) {
            for (n, v) in &l.own {
                if !own.contains_key(n) {
                    own.insert(n.clone(), v.clone());
                }
            }
            rest = l.parent.as_ref();
        }
        if rest.is_none() {
            own.retain(|_, v| v.is_some());
        }
        Layer::new(own, rest.cloned())
    }
}

/// Jedno źródło prawdy o właściwościach: pole, typ, wartość początkowa i nazwa CSS.
/// Pola `extra` nie są właściwościami, więc same mówią, jak powstają z wartości rodzica.
macro_rules! properties {
    ($style:ident, $table:ident
        inherited { $($(#[$im:meta])* $if:ident: $it:ty = $id:expr, $in:literal;)* }
        reset { $($(#[$rm:meta])* $rf:ident: $rt:ty = $rd:expr, $rn:literal;)* }
        extra { $($ef:ident: $et:ty = $pass:expr;)* }
    ) => {
        #[derive(Clone, PartialEq, Debug)]
        pub struct $style {
            $($(#[$im])* pub $if: $it,)*
            $($(#[$rm])* pub $rf: $rt,)*
            $(pub $ef: $et,)*
        }

        impl Default for $style {
            fn default() -> Self {
                $style { $($if: $id,)* $($rf: $rd,)* $($ef: <$et>::default(),)* }
            }
        }

        const $table: &[(&str, bool)] = &[$(($in, true),)* $(($rn, false),)*];

        // Ustawienia samego ruchu nie mają stanów pośrednich, więc nie używają wszystkich funkcji.
        #[allow(dead_code)]
        impl $style {
            #[allow(unused_variables)]
            /// Styl startowy dziecka: wartości dziedziczone od rodzica, reszta początkowa.
            pub fn inherit(parent: &$style) -> $style {
                $style { $($if: parent.$if.clone(),)* $($ef: $pass(&parent.$ef),)* ..$style::default() }
            }

            /// Ten sam styl z wartościami, które się dziedziczą, wziętymi z `from`.
            #[allow(unused_variables)]
            fn inheriting(&self, from: &$style) -> $style {
                $style { $($if: from.$if.clone(),)* $($ef: $pass(&from.$ef),)* ..self.clone() }
            }

            fn copy(&mut self, name: &str, from: &$style) {
                match name {
                    $($in => self.$if = from.$if.clone(),)*
                    $($rn => self.$rf = from.$rf.clone(),)*
                    _ => {}
                }
            }

            /// Ustawia stan pośredni między `a` i `b`. `None`, gdy wartości tej właściwości da się tylko przełączyć.
            fn mix(&mut self, name: &str, a: &$style, b: &$style, t: f32, k: &Mixer) -> Option<()> {
                match name {
                    $($in => self.$if = a.$if.mix(&b.$if, t, k)?,)*
                    $($rn => self.$rf = a.$rf.mix(&b.$rf, t, k)?,)*
                    _ => return None,
                }
                Some(())
            }

            /// Ustawia wartość `top` nałożoną na `under`. `None`, gdy takich wartości się nie dodaje.
            fn pile(&mut self, name: &str, under: &$style, top: &$style, k: &Mixer) -> Option<()> {
                match name {
                    $($in => self.$if = top.$if.pile(&under.$if, k)?,)*
                    $($rn => self.$rf = top.$rf.pile(&under.$rf, k)?,)*
                    _ => return None,
                }
                Some(())
            }

            /// The same style with every length `k` times larger, except for plain `f32` fields.
            fn grown(&self, k: f32) -> $style {
                $style { $($if: self.$if.grown(k),)* $($rf: self.$rf.grown(k),)* $($ef: self.$ef.clone(),)* }
            }

            fn same(&self, name: &str, o: &$style) -> bool {
                match name {
                    $($in => self.$if == o.$if,)*
                    $($rn => self.$rf == o.$rf,)*
                    _ => true,
                }
            }

            /// Czy dzieci dziedziczą po obu to samo.
            #[allow(unused_variables)]
            fn same_inherited(&self, o: &$style) -> bool {
                true $(&& self.$if == o.$if)* $(&& { let (a, b): ($et, $et) = ($pass(&self.$ef), $pass(&o.$ef)); a == b })*
            }
        }
    };
}

properties! { Style, LONGHANDS
    inherited {
        color: Color = Color::BLACK, "color";
        font_family: List<Box<str>> = None, "font-family";
        font_size: f32 = 16.0, "font-size";
        // Czy rozmiar pochodzi od długości podanej przez autora, a nie od słowa w rodzaju `medium`.
        absolute_size: bool = false, "absolute-size";
        font_weight: u16 = 400, "font-weight";
        italic: bool = false, "font-style";
        font_stretch: f32 = 100.0, "font-stretch";
        /// Język z atrybutu `lang`. Jak w Chromium przenosi go właściwość `-webkit-locale`.
        locale: Option<Rc<str>> = None, "locale";
        line_height: LineHeight = LineHeight::Normal, "line-height";
        letter_spacing: Len = Len::ZERO, "letter-spacing";
        word_spacing: Len = Len::ZERO, "word-spacing";
        text_align: TextAlign = TextAlign::Start, "text-align";
        text_transform: TextTransform = TextTransform::NONE, "text-transform";
        text_indent: Len = Len::ZERO, "text-indent";
        text_shadow: List<Shadow> = None, "text-shadow";
        white_space: WhiteSpace = WhiteSpace::Normal, "white-space";
        word_break: WordBreak = WordBreak::Normal, "word-break";
        overflow_wrap: OverflowWrap = OverflowWrap::Normal, "overflow-wrap";
        visible: bool = true, "visibility";
        cursor: Cursor = Cursor::Auto, "cursor";
        pointer_events: Pointing = Pointing::Auto, "pointer-events";
        selectable: bool = true, "user-select";
        accent: Option<Color> = None, "accent-color";
        list_style_type: ListStyle = ListStyle::Disc, "list-style-type";
        list_inside: bool = false, "list-style-position";
        border_collapse: bool = false, "border-collapse";
        border_spacing: (f32, f32) = (0.0, 0.0), "border-spacing";
        caption_bottom: bool = false, "caption-side";
        rtl: bool = false, "direction";
        /// Czy obowiązuje ciemny wariant kolorów. Gdy strona obsługuje oba, wybieramy jasny.
        dark: bool = false, "color-scheme";
        writing_mode: WritingMode = WritingMode::Horizontal, "writing-mode";
        /// Pary cudzysłowów. `None` to `auto`, a pusta lista to brak znaków.
        quotes: Option<Rc<[(Rc<str>, Rc<str>)]>> = None, "quotes";
    }
    reset {
        display: Display = Display::Inline, "display";
        position: Position = Position::Static, "position";
        float: Float = Float::None, "float";
        clear: Clear = Clear::None, "clear";
        z_index: Option<i32> = None, "z-index";
        overflow_x: Overflow = Overflow::Visible, "overflow-x";
        overflow_y: Overflow = Overflow::Visible, "overflow-y";
        border_box: bool = false, "box-sizing";
        width: Size = Size::Auto, "width";
        height: Size = Size::Auto, "height";
        min_width: Size = Size::Auto, "min-width";
        min_height: Size = Size::Auto, "min-height";
        max_width: Size = Size::Auto, "max-width";
        max_height: Size = Size::Auto, "max-height";
        aspect_ratio: Option<Ratio> = None, "aspect-ratio";
        top: Size = Size::Auto, "top";
        right: Size = Size::Auto, "right";
        bottom: Size = Size::Auto, "bottom";
        left: Size = Size::Auto, "left";
        margin_top: Size = Size::Len(Len::ZERO), "margin-top";
        margin_right: Size = Size::Len(Len::ZERO), "margin-right";
        margin_bottom: Size = Size::Len(Len::ZERO), "margin-bottom";
        margin_left: Size = Size::Len(Len::ZERO), "margin-left";
        padding_top: Len = Len::ZERO, "padding-top";
        padding_right: Len = Len::ZERO, "padding-right";
        padding_bottom: Len = Len::ZERO, "padding-bottom";
        padding_left: Len = Len::ZERO, "padding-left";
        border_top_width: f32 = 3.0, "border-top-width";
        border_right_width: f32 = 3.0, "border-right-width";
        border_bottom_width: f32 = 3.0, "border-bottom-width";
        border_left_width: f32 = 3.0, "border-left-width";
        border_top_style: BorderStyle = BorderStyle::None, "border-top-style";
        border_right_style: BorderStyle = BorderStyle::None, "border-right-style";
        border_bottom_style: BorderStyle = BorderStyle::None, "border-bottom-style";
        border_left_style: BorderStyle = BorderStyle::None, "border-left-style";
        border_top_color: Paint = Paint::Current, "border-top-color";
        border_right_color: Paint = Paint::Current, "border-right-color";
        border_bottom_color: Paint = Paint::Current, "border-bottom-color";
        border_left_color: Paint = Paint::Current, "border-left-color";
        radius_tl: (Len, Len) = (Len::ZERO, Len::ZERO), "border-top-left-radius";
        radius_tr: (Len, Len) = (Len::ZERO, Len::ZERO), "border-top-right-radius";
        radius_br: (Len, Len) = (Len::ZERO, Len::ZERO), "border-bottom-right-radius";
        radius_bl: (Len, Len) = (Len::ZERO, Len::ZERO), "border-bottom-left-radius";
        outline_width: f32 = 3.0, "outline-width";
        outline_style: BorderStyle = BorderStyle::None, "outline-style";
        outline_color: Paint = Paint::Current, "outline-color";
        outline_offset: f32 = 0.0, "outline-offset";
        bg_color: Paint = Paint::Color(Color::TRANSPARENT), "background-color";
        box_shadow: List<Shadow> = None, "box-shadow";
        opacity: f32 = 1.0, "opacity";
        vertical_align: VAlign = VAlign::Baseline, "vertical-align";
        decoration_line: u8 = 0, "text-decoration-line";
        decoration_color: Paint = Paint::Current, "text-decoration-color";
        decoration_style: LineStyle = LineStyle::Solid, "text-decoration-style";
        decoration_thickness: Thickness = Thickness::Auto, "text-decoration-thickness";
        /// Tekst na końcu wiersza, który nie mieści się w pudełku.
        ellipsis: Option<Rc<str>> = None, "text-overflow";
        flex_direction: FlexDirection = FlexDirection::Row, "flex-direction";
        flex_wrap: FlexWrap = FlexWrap::Nowrap, "flex-wrap";
        flex_grow: f32 = 0.0, "flex-grow";
        flex_shrink: f32 = 1.0, "flex-shrink";
        flex_basis: Size = Size::Auto, "flex-basis";
        order: i32 = 0, "order";
        justify_content: Align = Align::Normal, "justify-content";
        justify_items: Align = Align::Normal, "justify-items";
        justify_self: Align = Align::Auto, "justify-self";
        align_content: Align = Align::Normal, "align-content";
        align_items: Align = Align::Normal, "align-items";
        align_self: Align = Align::Auto, "align-self";
        /// Brak wartości to `normal`.
        row_gap: Option<Len> = None, "row-gap";
        column_gap: Option<Len> = None, "column-gap";
        /// Czy element pozycjonowany był blokowy, zanim `position` go przekształciło. Wtedy bez `top` stoi pod wierszem.
        was_block: bool = false, "was-block";
        /// Czy to główny element dokumentu. Jego `filter` nie zatrzymuje elementów `fixed`.
        top_element: bool = false, "top-element";
        grid_columns: Rc<Tracks> = Rc::default(), "grid-template-columns";
        grid_rows: Rc<Tracks> = Rc::default(), "grid-template-rows";
        grid_areas: List<Vec<Box<str>>> = None, "grid-template-areas";
        grid_auto_columns: List<Track> = None, "grid-auto-columns";
        grid_auto_rows: List<Track> = None, "grid-auto-rows";
        /// Czy układać kolumnami i czy gęsto.
        grid_flow: (bool, bool) = (false, false), "grid-auto-flow";
        grid_lanes: Lanes = Lanes::default(), "grid-lanes-direction";
        lanes_dense: bool = false, "grid-lanes-pack";
        /// Różnica położeń, której `grid-lanes` nie zauważa. Brak wartości to `normal`.
        fit_tolerance: Option<Len> = None, "fit-tolerance";
        grid_row_start: GridLine = GridLine::Auto, "grid-row-start";
        grid_row_end: GridLine = GridLine::Auto, "grid-row-end";
        grid_column_start: GridLine = GridLine::Auto, "grid-column-start";
        grid_column_end: GridLine = GridLine::Auto, "grid-column-end";
        table_fixed: bool = false, "table-layout";
        transform: List<Transform> = None, "transform";
        /// Krok, który działa przed `transform`: zawsze `Transform::Translate`, a w następnych polach obrót i skala.
        translate: Option<Transform> = None, "translate";
        rotate: Option<Transform> = None, "rotate";
        scale: Option<Transform> = None, "scale";
        /// `None` to środek elementu, a w rysunku SVG początek układu.
        transform_origin: Option<(Len, Len, f32)> = None, "transform-origin";
        object_fit: ObjectFit = ObjectFit::Fill, "object-fit";
        object_position: (Len, Len) = CENTER, "object-position";
        content: List<Content> = None, "content";
        counter_reset: List<(Rc<str>, i32)> = None, "counter-reset";
        counter_increment: List<(Rc<str>, i32)> = None, "counter-increment";
        counter_set: List<(Rc<str>, i32)> = None, "counter-set";
        /// Prostokąt `clip`: góra, prawo, dół, lewo. Brak wartości to krawędź pudełka.
        clip: Option<[Option<f32>; 4]> = None, "clip";
        /// Czy kontrolkę rysuje przeglądarka. Włącza to arkusz przeglądarki.
        native: bool = false, "appearance";
    }
    extra {
        // `visibility: collapse`: wiersz albo kolumna tabeli bez miejsca.
        folded: bool = |v: &bool| *v;
        vars: Vars = Rc::clone;
        // Zmienne, które przez `@property` nie są dziedziczone.
        own_vars: Option<Vars> = |_| None;
        rare: Rc<Rare> = Rare::pass;
        // Cechy OpenType, które razem dają `font-variant-*`, `font-feature-settings` i `letter-spacing`.
        font_features: List<Feature> = Clone::clone;
        // What `font-palette` means for the families of this element.
        font_palettes: List<font::Palette> = Clone::clone;
    }
}

const CENTER: (Len, Len) = (Len::Linear { px: 0.0, pct: 0.5 }, Len::Linear { px: 0.0, pct: 0.5 });

// Obrazy tła, maski, efekty, SVG i rzadsze ustawienia fontu. Prawie żaden element ich nie zmienia, więc wszystkie dzielą jeden obiekt.
properties! { Rare, RARE
    inherited {
        fill: Fill = Fill::Paint(Paint::Color(Color::BLACK)), "fill";
        fill_opacity: f32 = 1.0, "fill-opacity";
        fill_even_odd: bool = false, "fill-rule";
        /// Do jakiej linii pisma nad i pod wierszem przycina `text-box-trim`. `None` to `auto`.
        text_edge: Option<(TextEdge, TextEdge)> = None, "text-box-edge";
        /// Tekst na końcu ostatniego widocznego wiersza.
        block_ellipsis: Option<Rc<str>> = None, "block-ellipsis";
        clip_even_odd: bool = false, "clip-rule";
        /// Czy filtry SVG liczą na kolorach proporcjonalnych do światła, a nie na zapisanych w sRGB.
        filter_linear: bool = true, "color-interpolation-filters";
        stroke: Fill = Fill::None, "stroke";
        stroke_opacity: f32 = 1.0, "stroke-opacity";
        stroke_width: Len = Len::px(1.0), "stroke-width";
        line_cap: LineCap = LineCap::Butt, "stroke-linecap";
        line_join: LineJoin = LineJoin::Miter, "stroke-linejoin";
        miter_limit: f32 = 4.0, "stroke-miterlimit";
        dashes: List<Len> = None, "stroke-dasharray";
        dash_offset: Len = Len::ZERO, "stroke-dashoffset";
        stroke_first: bool = false, "paint-order";
        crisp: bool = false, "shape-rendering";
        text_anchor: TextAnchor = TextAnchor::Start, "text-anchor";
        marker_start: Option<Rc<str>> = None, "marker-start";
        marker_mid: Option<Rc<str>> = None, "marker-mid";
        marker_end: Option<Rc<str>> = None, "marker-end";
        kerning: bool = true, "font-kerning";
        optimize_speed: bool = false, "text-rendering";
        variant_ligatures: List<Feature> = None, "font-variant-ligatures";
        variant_caps: List<Feature> = None, "font-variant-caps";
        variant_numeric: List<Feature> = None, "font-variant-numeric";
        variant_east_asian: List<Feature> = None, "font-variant-east-asian";
        variant_position: List<Feature> = None, "font-variant-position";
        /// Nazwane odmiany i to, czy włączyć dawne formy liter.
        alternates: (List<font::Alternate>, bool) = (None, false), "font-variant-alternates";
        feature_settings: List<Feature> = None, "font-feature-settings";
        variation_settings: List<(Tag, f32)> = None, "font-variation-settings";
        optical_sizing: bool = true, "font-optical-sizing";
        palette: FontPalette = FontPalette::Normal, "font-palette";
        size_adjust: Option<font::Adjust> = None, "font-size-adjust";
        orphans: u16 = 2, "orphans";
        widows: u16 = 2, "widows";
        synthesis: [bool; 3] = [true; 3], "font-synthesis";
        /// Kolor liter, gdy ma być inny niż `color`.
        text_fill: Option<Paint> = None, "text-fill-color";
        text_stroke: f32 = 0.0, "text-stroke-width";
        text_stroke_color: Paint = Paint::Current, "text-stroke-color";
        /// Szerokość tabulatora: liczba spacji albo piksele, gdy druga wartość to prawda.
        tab_size: (f32, bool) = (8.0, false), "tab-size";
        wrap_style: WrapStyle = WrapStyle::Auto, "text-wrap-style";
        align_last: Option<TextAlign> = None, "text-align-last";
        line_break: LineBreak = LineBreak::Auto, "line-break";
        hyphens: Hyphens = Hyphens::Manual, "hyphens";
        /// Text shown where a word is divided. `None` is `auto`.
        hyphen: Option<Rc<str>> = None, "hyphenate-character";
        /// Fewest letters in a word divided automatically, before the hyphen and after it.
        hyphen_limits: [u8; 3] = [5, 2, 2], "hyphenate-limit-chars";
        justify: TextJustify = TextJustify::Auto, "text-justify";
        /// `text-indent` with `hanging` and with `each-line`.
        indent_rule: (bool, bool) = (false, false), "-rf-indent-rule";
        /// Gap between ideographs and: letters, digits.
        autospace: (bool, bool) = (false, false), "text-autospace";
        underline_offset: Option<f32> = None, "text-underline-offset";
        /// Położenie i to, czy w kolumnie podkreślenie stoi z prawej. Bez strony decyduje język.
        underline_position: (UnderlineAt, Option<bool>) = (UnderlineAt::Auto, None), "text-underline-position";
        skip_ink: bool = true, "text-decoration-skip-ink";
        skip_spaces: SkipSpaces = SkipSpaces::Edges(true, true), "text-decoration-skip-spaces";
        list_image: Image = Image::None, "list-style-image";
        /// Znacznik inny niż rodzaje z `ListStyle`: nazwa stylu numeracji, `symbols()` albo gotowy tekst.
        numbering: Option<Numbering> = None, "list-style-text";
        text_orientation: TextOrientation = TextOrientation::Mixed, "text-orientation";
        emphasis: Emphasis = Emphasis::None, "text-emphasis-style";
        emphasis_color: Paint = Paint::Current, "text-emphasis-color";
        caret_color: Paint = Paint::Current, "caret-color";
        rendering: Rendering = Rendering::Auto, "image-rendering";
        /// Pod tekstem zamiast nad nim, a w kolumnie z lewej zamiast z prawej. `None` to `auto`, zależne od języka.
        emphasis_position: Option<(bool, bool)> = Some((false, false)), "text-emphasis-position";
        ruby_under: bool = false, "ruby-position";
        /// The product of `zoom` on the element and all its ancestors. Lengths in the style already include it.
        zoomed: f32 = 1.0, "zoomed";
        /// Ile cyfr z rzędu składa się w jeden znak kolumny. Największa wartość to cały tekst elementu.
        text_combine: u8 = 0, "text-combine-upright";
    }
    reset {
        bg_image: List<Image> = None, "background-image";
        bg_position: List<(Len, Len)> = None, "background-position";
        bg_size: List<BgSize> = None, "background-size";
        bg_repeat: List<(Repeat, Repeat)> = None, "background-repeat";
        bg_clip: List<BgBox> = None, "background-clip";
        bg_origin: List<BgBox> = None, "background-origin";
        /// Czy warstwa tła stoi w miejscu przy przewijaniu strony.
        bg_attach: List<Attach> = None, "background-attachment";
        bg_blend: List<Blend> = None, "background-blend-mode";
        border_image: Option<Rc<BorderImage>> = None, "border-image";
        filter: List<Filter> = None, "filter";
        backdrop: List<Filter> = None, "backdrop-filter";
        blend: Blend = Blend::Normal, "mix-blend-mode";
        isolate: bool = false, "isolation";
        clip_path: Option<Rc<ClipPath>> = None, "clip-path";
        zoom: f32 = 1.0, "zoom";
        offset_path: Option<Rc<OffsetPath>> = None, "offset-path";
        offset_distance: Len = Len::ZERO, "offset-distance";
        offset_rotate: Turn = Turn { auto: true, angle: 0.0 }, "offset-rotate";
        /// The point of the element that lies on the path. `None` is `auto`: the origin of the transform.
        offset_anchor: Option<(Len, Len)> = None, "offset-anchor";
        /// `None` is `normal`, and `Some(None)` is `auto`: where the element would be without the path.
        offset_position: Option<Option<(Len, Len)>> = None, "offset-position";
        /// Insets of the part of a picture that stands in for the whole.
        view_box: Option<Rc<[Len; 4]>> = None, "object-view-box";
        shape_outside: Option<Rc<Outside>> = None, "shape-outside";
        shape_margin: Len = Len::ZERO, "shape-margin";
        shape_threshold: f32 = 0.0, "shape-image-threshold";
        scrollbar_none: bool = false, "scrollbar-width";
        scroll_margin_top: f32 = 0.0, "scroll-margin-top";
        scroll_margin_right: f32 = 0.0, "scroll-margin-right";
        scroll_margin_bottom: f32 = 0.0, "scroll-margin-bottom";
        scroll_margin_left: f32 = 0.0, "scroll-margin-left";
        scroll_padding_top: Size = Size::Auto, "scroll-padding-top";
        scroll_padding_right: Size = Size::Auto, "scroll-padding-right";
        scroll_padding_bottom: Size = Size::Auto, "scroll-padding-bottom";
        scroll_padding_left: Size = Size::Auto, "scroll-padding-left";
        anchor_name: List<Rc<str>> = None, "anchor-name";
        anchor_scope: Option<Rc<anchor::Reach>> = None, "anchor-scope";
        position_anchor: anchor::Target = anchor::Target::Normal, "position-anchor";
        position_area: Option<anchor::Area> = None, "position-area";
        position_visibility: anchor::Visibility = anchor::Visibility::INITIAL, "position-visibility";
        try_fallbacks: List<anchor::Try> = None, "position-try-fallbacks";
        try_order: anchor::Order = anchor::Order::Normal, "position-try-order";
        /// Gotowe style miejsc zapasowych. Wylicza je kaskada.
        options: List<Rc<Style>> = None, "-rf-position-options";
        stop_color: Paint = Paint::Color(Color::BLACK), "stop-color";
        stop_opacity: f32 = 1.0, "stop-opacity";
        // Położenie i promienie kształtów SVG. `None` zostawia wartość atrybutowi.
        svg_x: Option<Len> = None, "x";
        svg_y: Option<Len> = None, "y";
        svg_cx: Option<Len> = None, "cx";
        svg_cy: Option<Len> = None, "cy";
        svg_r: Option<Len> = None, "r";
        svg_rx: Option<Len> = None, "rx";
        svg_ry: Option<Len> = None, "ry";
        flood_color: Paint = Paint::Color(Color::BLACK), "flood-color";
        flood_opacity: f32 = 1.0, "flood-opacity";
        lighting_color: Paint = Paint::Color(Color::WHITE), "lighting-color";
        // Przesunięcie linii bazowej tekstu w górę, w ułamku wielkości pisma.
        baseline: f32 = 0.0, "dominant-baseline";
        mask_image: List<Image> = None, "mask-image";
        mask_position: List<(Len, Len)> = None, "mask-position";
        mask_size: List<BgSize> = None, "mask-size";
        mask_repeat: List<(Repeat, Repeat)> = None, "mask-repeat";
        /// `None` to `no-clip`.
        mask_clip: List<Option<RefBox>> = None, "mask-clip";
        mask_origin: List<RefBox> = None, "mask-origin";
        // Punkt listy, którego `display` nie jest samym `list-item`.
        item: bool = false, "display-item";
        mask_composite: List<Composite> = None, "mask-composite";
        /// Czy maskuje jasność, a nie alfa. `None` zostawia wybór źródłu maski.
        mask_mode: List<Option<bool>> = None, "mask-mode";
        mask_alpha: bool = false, "mask-type";
        mask_border: Option<Rc<BorderImage>> = None, "mask-border";
        mask_border_luminance: bool = false, "mask-border-mode";
        column_count: Option<u16> = None, "column-count";
        column_width: Option<f32> = None, "column-width";
        column_height: Option<f32> = None, "column-height";
        column_wrap: Option<bool> = None, "column-wrap";
        /// Czy kolumny zapełniają się po kolei, zamiast wyrównywać wysokość.
        column_fill_auto: bool = false, "column-fill";
        column_span_all: bool = false, "column-span";
        // Linie w odstępach. Brak listy to wartość początkowa: 3 px, `none` i kolor tekstu.
        column_rule_width: List<Run<f32>> = None, "column-rule-width";
        column_rule_style: List<Run<BorderStyle>> = None, "column-rule-style";
        column_rule_color: List<Run<Paint>> = None, "column-rule-color";
        column_rule_break: Cut = Cut::Normal, "column-rule-break";
        column_rule_beside: Beside = Beside::Normal, "column-rule-visibility-items";
        column_rule_cap_start: Inset = Some(Len::ZERO), "column-rule-inset-cap-start";
        column_rule_cap_end: Inset = Some(Len::ZERO), "column-rule-inset-cap-end";
        column_rule_junction_start: Inset = Some(Len::ZERO), "column-rule-inset-junction-start";
        column_rule_junction_end: Inset = Some(Len::ZERO), "column-rule-inset-junction-end";
        row_rule_width: List<Run<f32>> = None, "row-rule-width";
        row_rule_style: List<Run<BorderStyle>> = None, "row-rule-style";
        row_rule_color: List<Run<Paint>> = None, "row-rule-color";
        row_rule_break: Cut = Cut::Normal, "row-rule-break";
        row_rule_beside: Beside = Beside::Normal, "row-rule-visibility-items";
        row_rule_cap_start: Inset = Some(Len::ZERO), "row-rule-inset-cap-start";
        row_rule_cap_end: Inset = Some(Len::ZERO), "row-rule-inset-cap-end";
        row_rule_junction_start: Inset = Some(Len::ZERO), "row-rule-inset-junction-start";
        row_rule_junction_end: Inset = Some(Len::ZERO), "row-rule-inset-junction-end";
        /// Czy linie między kolumnami leżą nad liniami między wierszami.
        rule_overlap: bool = false, "rule-overlap";
        break_before: Break = Break::Auto, "break-before";
        break_after: Break = Break::Auto, "break-after";
        break_inside: Break = Break::Auto, "break-inside";
        decoration_clone: bool = false, "box-decoration-break";
        /// O ile skrócić linię na początku i na końcu tekstu. `None` to `auto`.
        decoration_inset: Option<(Len, Len)> = Some((Len::ZERO, Len::ZERO)), "text-decoration-inset";
        unicode_bidi: UnicodeBidi = UnicodeBidi::Normal, "unicode-bidi";
        container_type: ContainerType = ContainerType::Normal, "container-type";
        container_name: List<Box<str>> = None, "container-name";
        transform_box: TransformBox = TransformBox::View, "transform-box";
        perspective: Option<f32> = None, "perspective";
        perspective_origin: (Len, Len) = CENTER, "perspective-origin";
        /// Czy dzieci leżą we wspólnej przestrzeni z elementem (`transform-style: preserve-3d`).
        preserve: bool = false, "transform-style";
        hide_back: bool = false, "backface-visibility";
        /// Czy element tworzy kontekst nakładania i czy jest punktem odniesienia także dla `position: fixed`.
        /// Zapowiedziane zmiany: czy tworzą kontekst nakładania, punkt odniesienia dla `position: fixed` i granicę dla `backdrop-filter`.
        will: ((bool, bool), bool) = ((false, false), false), "will-change";
        /// To samo, ale na czas animacji właściwości, od których to zależy.
        lifted: (bool, bool) = (false, false), "lifted";
        contain: Contain = Contain::NONE, "contain";
        /// Od którego pudełka i o ile dalej przycina `overflow: clip`.
        clip_margin: (BgBox, f32) = (BgBox::Padding, 0.0), "overflow-clip-margin";
        /// Składniki `contain`, które wynikają z `content-visibility`.
        content_visibility: Contain = Contain::NONE, "content-visibility";
        /// Ile wierszy zostawić (zero to bez ograniczenia) i czy uciąć treść, która nie mieści się w wysokości.
        max_lines: (u32, bool) = (0, true), "max-lines";
        /// The height of an initial letter in lines, 0 for `normal`, and how many of them it sinks.
        initial_letter: (f32, Sink) = (0.0, Sink::Auto), "initial-letter";
        /// The box of an initial letter, in pixels: the baseline and the least height, both from the top of the first line,
        /// and how far down the letter pushes that line.
        letter: [f32; 3] = [0.0; 3], "-rf-letter";
        carry: Continue = Continue::Normal, "continue";
        text_trim: TextTrim = TextTrim::None, "text-box-trim";
        /// Which white space goes away: before the box, behind it (2) and at the edges inside (4).
        space_trim: u8 = 0, "white-space-trim";
        box_vertical: bool = false, "box-orient";
        box_flex: f32 = 0.0, "box-flex";
        // Kontener ma dawne `-webkit-box`, więc jego elementy słuchają `-webkit-box-flex`.
        old_box: bool = false, "old-box";
        contain_width: Hint = Hint::default(), "contain-intrinsic-width";
        contain_height: Hint = Hint::default(), "contain-intrinsic-height";
    }
    extra {
        // Przejścia i animacje. Element bez nich płaci za nie jednym wskaźnikiem.
        moves: Option<Rc<Moves>> = |_: &_| None;
    }
}

// Czasy są w sekundach, a brak listy oznacza wartość początkową.
properties! { Moves, MOVES
    inherited {}
    reset {
        transition_property: List<Rc<str>> = None, "transition-property";
        transition_duration: List<f32> = None, "transition-duration";
        transition_delay: List<f32> = None, "transition-delay";
        transition_easing: List<Easing> = None, "transition-timing-function";
        transition_discrete: List<bool> = None, "transition-behavior";
        /// `None` na liście to `none`.
        animation_name: List<Option<Rc<str>>> = None, "animation-name";
        animation_duration: List<f32> = None, "animation-duration";
        animation_delay: List<f32> = None, "animation-delay";
        animation_easing: List<Easing> = None, "animation-timing-function";
        animation_iterations: List<f32> = None, "animation-iteration-count";
        animation_direction: List<Direction> = None, "animation-direction";
        animation_fill: List<FillMode> = None, "animation-fill-mode";
        animation_paused: List<bool> = None, "animation-play-state";
        animation_stacking: List<Stacking> = None, "animation-composition";
        animation_timeline: List<Line> = None, "animation-timeline";
        animation_range_start: List<Edge> = None, "animation-range-start";
        animation_range_end: List<Edge> = None, "animation-range-end";
        // Timelines the element gives to others.
        scroll_line_name: List<Option<Rc<str>>> = None, "scroll-timeline-name";
        scroll_line_axis: List<Axis> = None, "scroll-timeline-axis";
        view_line_name: List<Option<Rc<str>>> = None, "view-timeline-name";
        view_line_axis: List<Axis> = None, "view-timeline-axis";
        view_line_inset: List<Insets> = None, "view-timeline-inset";
        /// `all` stands for itself.
        timeline_scope: List<Rc<str>> = None, "timeline-scope";
    }
    extra {}
}

/// Kopiuje właściwości ruchu o nazwach zaczynających się od `prefix`.
pub(crate) fn copy_moves(to: &mut Moves, from: &Moves, prefix: &str) {
    MOVES.iter().filter(|m| m.0.starts_with(prefix)).for_each(|m| to.copy(m.0, from));
}

/// Pola pomocnicze, które nie są właściwościami widocznymi dla strony.
const HELPERS: &[&str] = &["absolute-size", "locale", "was-block", "top-element", "list-style-text", "appearance", "lifted", "-rf-position-options", "old-box", "-rf-indent-rule", "-rf-letter"];

/// Właściwości, których według specyfikacji nie da się animować.
const STILL: &[&str] = &["contain", "container-type", "container-name", "will-change", "direction", "writing-mode"];

fn longhands() -> impl Iterator<Item = &'static (&'static str, bool)> {
    LONGHANDS.iter().chain(RARE).chain(MOVES)
}

impl Rare {
    /// Wartości dla dziecka. Jeśli rodzic zmienił tylko to, co się dziedziczy, albo nic, wystarczy ten sam obiekt.
    fn pass(parent: &Rc<Rare>) -> Rc<Rare> {
        thread_local! {
            static INITIAL: Rc<Rare> = Rc::default();
        }
        if INITIAL.with(|i| Rc::ptr_eq(i, parent)) {
            return parent.clone();
        }
        let child = Rare::inherit(parent);
        if child == **parent {
            return parent.clone();
        }
        INITIAL.with(|i| if child == **i { i.clone() } else { Rc::new(child) })
    }
}

impl Style {
    /// Czy element jest punktem listy ze znacznikiem.
    pub fn is_item(&self) -> bool {
        self.display == Display::ListItem || self.rare.item
    }

    fn moves(&mut self) -> &mut Moves {
        Rc::make_mut(Rc::make_mut(&mut self.rare).moves.get_or_insert_default())
    }

    /// Właściwości, które różnią się w obu stylach. Pola pomocnicze się nie liczą.
    pub(crate) fn differ<'a>(&'a self, o: &'a Style) -> impl Iterator<Item = &'static str> + 'a {
        let own = LONGHANDS.iter().filter(|l| !self.same(l.0, o));
        let rare = RARE.iter().filter(|l| !Rc::ptr_eq(&self.rare, &o.rare) && !self.rare.same(l.0, &o.rare));
        own.chain(rare).map(|l| l.0).filter(|n| !HELPERS.contains(n))
    }

    pub(crate) fn same_value(&self, name: &str, o: &Style) -> bool {
        self.same(name, o) && self.rare.same(name, &o.rare)
    }

    /// Kopiuje jedną właściwość razem z polami pomocniczymi.
    pub(crate) fn take(&mut self, name: &str, from: &Style) {
        if RARE.iter().any(|l| l.0 == name) {
            Rc::make_mut(&mut self.rare).copy(name, &from.rare);
        } else {
            self.copy(name, from);
        }
        if name == "list-style-type" {
            Rc::make_mut(&mut self.rare).numbering = from.rare.numbering.clone();
        }
    }

    /// Ustawia właściwość na stan pośredni albo `None`, gdy między wartościami nie ma nic pośredniego.
    pub(crate) fn between(&mut self, name: &str, a: &Style, b: &Style, t: f32) -> Option<()> {
        let k = Mixer { from: a.color, to: b.color, name, gather: false };
        if RARE.iter().any(|l| l.0 == name) { Rc::make_mut(&mut self.rare).mix(name, &a.rare, &b.rare, t, &k) } else { self.mix(name, a, b, t, &k) }
    }

    /// Nakłada wartość `top` na tę, którą styl już ma. `gather` sumuje listy element po elemencie, zamiast je łączyć.
    pub(crate) fn add(&mut self, name: &str, top: &Style, gather: bool) -> Option<()> {
        let k = Mixer { from: top.color, to: self.color, name, gather };
        let under = self.clone();
        if RARE.iter().any(|l| l.0 == name) { Rc::make_mut(&mut self.rare).pile(name, &under.rare, &top.rare, &k) } else { self.pile(name, &under, top, &k) }
    }

    /// Czy style różnią się tylko tym, co działa na element jako całość: przekształceniem, przezroczystością i filtrem.
    pub fn same_inside(&self, o: &Style) -> bool {
        let mut s = self.clone();
        s.opacity = o.opacity;
        (s.transform, s.translate, s.rotate, s.scale) = (o.transform.clone(), o.translate.clone(), o.rotate.clone(), o.scale.clone());
        if self.rare.filter != o.rare.filter {
            Rc::make_mut(&mut s.rare).filter = o.rare.filter.clone();
        }
        if self.rare.offset_path.is_some() && o.rare.offset_path.is_some() && (&self.rare.offset_distance, &self.rare.offset_path) != (&o.rare.offset_distance, &o.rare.offset_path) {
            let (r, o) = (Rc::make_mut(&mut s.rare), &o.rare);
            (r.offset_distance, r.offset_path) = (o.offset_distance.clone(), o.offset_path.clone());
        }
        s == *o
    }

    /// Whether the lines at the text have the same shape.
    pub fn same_lines(&self, o: &Style) -> bool {
        let of = |s: &Style| (s.decoration_line, s.decoration_style, s.decoration_thickness, s.rare.underline_offset);
        of(self) == of(o)
    }

    /// Whether the styles differ only in what [`List::recolor`] in the painting crate can replace: colours, lines at the text
    /// and the place of the background, which placeholders of content move all the time.
    pub fn same_but_ink(&self, o: &Style) -> bool {
        self.inked(o) == *o
    }

    /// Whether the colours and the lines at the text are the same.
    pub fn same_ink(&self, o: &Style) -> bool {
        *self == self.inked(o)
    }

    /// The style with the colours and the lines at the text of another one.
    pub fn inked(&self, o: &Style) -> Style {
        let mut s = self.clone();
        (s.color, s.bg_color, s.decoration_color) = (o.color, o.bg_color, o.decoration_color);
        (s.decoration_line, s.decoration_style, s.decoration_thickness) = (o.decoration_line, o.decoration_style, o.decoration_thickness);
        if s.rare.underline_offset != o.rare.underline_offset {
            Rc::make_mut(&mut s.rare).underline_offset = o.rare.underline_offset;
        }
        s.lay_ground(o);
        (s.border_top_color, s.border_right_color, s.border_bottom_color, s.border_left_color) = (o.border_top_color, o.border_right_color, o.border_bottom_color, o.border_left_color);
        s
    }

    fn lay_ground(&mut self, o: &Style) {
        if !self.same_ground(o) {
            let r = Rc::make_mut(&mut self.rare);
            (r.bg_position, r.bg_size) = (o.rare.bg_position.clone(), o.rare.bg_size.clone());
        }
    }

    /// Whether the styles differ only in the place of the background images.
    pub fn same_but_ground(&self, o: &Style) -> bool {
        let mut s = self.clone();
        s.lay_ground(o);
        s == *o
    }

    /// Whether the background images lie in the same place.
    pub fn same_ground(&self, o: &Style) -> bool {
        (&self.rare.bg_position, &self.rare.bg_size) == (&o.rare.bg_position, &o.rare.bg_size)
    }

    pub fn border_colors(&self) -> [Color; 4] {
        [self.border_top_color, self.border_right_color, self.border_bottom_color, self.border_left_color].map(|c| c.resolve(self.color))
    }

    /// The colour of the letters.
    pub fn ink(&self) -> Color {
        self.rare.text_fill.map_or(self.color, |c| c.resolve(self.color))
    }

    /// The style under a `zoom` that is `k` times larger.
    pub fn magnified(&self, k: f32) -> Style {
        let mut s = self.grown(k);
        for v in [
            &mut s.font_size, &mut s.border_spacing.0, &mut s.border_spacing.1, &mut s.outline_width, &mut s.outline_offset,
            &mut s.border_top_width, &mut s.border_right_width, &mut s.border_bottom_width, &mut s.border_left_width,
        ] {
            *v *= k;
        }
        s.clip.iter_mut().flatten().flatten().for_each(|v| *v *= k);
        let mut r = s.rare.grown(k);
        (r.text_stroke, r.zoomed, r.clip_margin.1) = (r.text_stroke * k, r.zoomed * k, r.clip_margin.1 * k);
        if r.tab_size.1 {
            r.tab_size.0 *= k;
        }
        for v in [&mut r.underline_offset, &mut r.column_width, &mut r.column_height, &mut r.perspective] {
            *v = v.map(|v| v * k);
        }
        for rule in [&mut r.column_rule_width, &mut r.row_rule_width] {
            *rule = rule.as_ref().map(|l| l.iter().map(|run| Run { times: run.times, values: run.values.iter().map(|v| v * k).collect() }).collect());
        }
        s.rare = Rc::new(r);
        s
    }

    /// The only initial lengths other than zero that do not inherit.
    pub(crate) fn initial_lines(&mut self) {
        let medium = whole_line(3.0 * self.rare.zoomed);
        (self.border_top_width, self.border_right_width, self.border_bottom_width, self.border_left_width, self.outline_width) = (medium, medium, medium, medium, medium);
    }

    /// Initial values under a `zoom`.
    pub(crate) fn initial(zoom: f32) -> Style {
        let mut s = Style::default();
        if zoom != 1.0 {
            s = s.magnified(zoom);
            s.initial_lines();
        }
        s
    }

    /// Czy dzieci dostają od obu stylów te same wartości dziedziczone.
    pub fn passes_same(&self, o: &Style) -> bool {
        self.same_inherited(o) && (Rc::ptr_eq(&self.rare, &o.rare) || self.rare.same_inherited(&o.rare)) && (Rc::ptr_eq(&self.vars, &o.vars) || self.vars == o.vars)
    }

    /// Zbiera ustawienia fontu w jedną listę cech.
    pub fn collect_features(&mut self, known: &[font::Named], palettes: &[font::NamedPalette]) {
        let named = self.rare.alternates.0.as_ref().map(|a| font::named(a, self.font_family.as_deref().unwrap_or_default(), known));
        self.font_features = list(font::features(&self.rare, self.letter_spacing != Len::ZERO, named.unwrap_or_default()));
        let any = |base| Some([(None, base, Vec::new())].into());
        self.font_palettes = match &self.rare.palette {
            FontPalette::Normal => None,
            FontPalette::Light => any(-1),
            FontPalette::Dark => any(-2),
            // The last rule wins, so it comes first.
            FontPalette::Named(name) => list(palettes.iter().rev().filter(|p| *p.0 == **name).flat_map(|p| p.1.iter().cloned()).collect()),
        };
    }

    /// The part of a picture of this size chosen by `object-view-box`: its corner and size. `None` is the whole.
    pub fn view_box(&self, (w, h): (f32, f32)) -> Option<[f32; 4]> {
        let [top, right, bottom, left] = &**self.rare.view_box.as_ref()?;
        let (x, y) = (left.resolve(w), top.resolve(h));
        Some([x, y, w - x - right.resolve(w), h - y - bottom.resolve(h)]).filter(|v| v[2] > 0.0 && v[3] > 0.0)
    }

    /// The style of a list marker without its own rules: all its digits are equally wide.
    /// `last` is the style of the previous list item with its marker. What they share isn't copied again.
    pub fn marker(&self, last: Option<(&Style, &Style)>) -> Style {
        let mut s = self.clone();
        s.text_transform = TextTransform::NONE;
        if let Some((_, marker)) = last.filter(|(own, _)| Rc::ptr_eq(&own.rare, &self.rare) && own.font_features == self.font_features) {
            (s.rare, s.font_features) = (marker.rare.clone(), marker.font_features.clone());
            return s;
        }
        let own = self.font_features.iter().flat_map(|l| l.iter()).copied();
        s.font_features = list(std::iter::once((font::tag(b"tnum"), 1)).chain(own).collect());
        Rc::make_mut(&mut s.rare).unicode_bidi = UnicodeBidi::Isolate;
        s
    }

    /// Space added after every letter, in pixels.
    pub fn letter_gap(&self) -> f32 {
        self.letter_spacing.resolve(self.font_size)
    }

    /// Space added to every space, in pixels.
    pub fn word_gap(&self) -> f32 {
        self.word_spacing.resolve(self.font_size)
    }

    pub fn transformed(&self) -> bool {
        self.transform.is_some() || self.translate.is_some() || self.rotate.is_some() || self.scale.is_some() || self.rare.offset_path.is_some()
    }

    /// How many of the [`steps`](Self::steps) come before `transform`.
    pub fn steps_before(&self) -> usize {
        [&self.translate, &self.rotate, &self.scale].into_iter().flatten().count()
    }

    /// Wszystkie kroki przekształcenia w kolejności, w jakiej się je składa.
    pub fn steps(&self) -> impl Iterator<Item = &Transform> {
        [&self.translate, &self.rotate, &self.scale].into_iter().flatten().chain(self.transform.iter().flat_map(|l| l.iter()))
    }

    /// Czy element jest punktem odniesienia dla potomków, także tych z `position: fixed`.
    pub fn anchors_fixed(&self) -> bool {
        let r = &self.rare;
        self.transformed() || !self.top_element && (r.filter.is_some() || r.backdrop.is_some()) || r.perspective.is_some() || r.preserve || r.will.0.1 || r.lifted.1 || r.contain.layout || r.contain.paint
    }

    /// Czy element jest punktem odniesienia dla absolutnie pozycjonowanych potomków.
    pub fn anchors(&self) -> bool {
        self.position != Position::Static || self.anchors_fixed()
    }

    /// Natywna kontrolka ma w układzie ramkę 2 px, ale widać z niej cienką linię, a reszta wygląda jak wnętrze.
    pub(crate) fn flat_rim(&mut self) {
        macro_rules! side {
            ($($style:ident $width:ident $padding:ident)*) => { $(
                self.$style = BorderStyle::Solid;
                let inside = (self.$width - 1.0).max(0.0);
                self.$width -= inside;
                self.$padding = std::mem::replace(&mut self.$padding, Len::ZERO).add(Len::px(inside));
            )* };
        }
        side!(border_top_style border_top_width padding_top border_right_style border_right_width padding_right
            border_bottom_style border_bottom_width padding_bottom border_left_style border_left_width padding_left);
    }

    /// Czy style dają ten sam układ, więc po zmianie wystarczy przemalować. Lista działa na odwrót:
    /// wymieniamy pola, które na pewno nie ruszają układu, a każda inna różnica wymaga jego przeliczenia.
    pub fn same_layout(&self, o: &Style) -> bool {
        let mut s = self.clone();
        macro_rules! ignore {
            ($($f:ident)*) => { $(if s.$f != o.$f { s.$f = o.$f.clone(); })* };
        }
        ignore!(
            color text_shadow visible cursor pointer_events selectable accent z_index opacity vars own_vars
            border_top_color border_right_color border_bottom_color border_left_color
            border_top_style border_right_style border_bottom_style border_left_style
            radius_tl radius_tr radius_br radius_bl outline_width outline_style outline_color outline_offset
            bg_color box_shadow rare clip
            decoration_line decoration_color decoration_style decoration_thickness
            transform translate rotate scale transform_origin object_fit object_position
        );
        let split = |s: &Style| {
            let r = &s.rare;
            let columns = (r.column_count, r.column_width, r.column_height, r.column_wrap, r.column_fill_auto, r.column_span_all);
            (columns, r.break_before, r.break_after, r.break_inside, r.orphans, r.widows, r.decoration_clone, r.contain, r.max_lines, r.carry, (r.block_ellipsis.clone(), r.text_trim, r.text_edge, r.space_trim))
        };
        if !Rc::ptr_eq(&self.rare, &o.rare) && (split(self) != split(o) || !self.rare.same_rules(&o.rare)) || self.rare.ruled() && self.color != o.color {
            return false;
        }
        // Cechy OpenType porównuje już lista `font_features`.
        let rare = |s: &Style| {
            let r = &s.rare;
            let attached = (r.anchor_name.clone(), r.anchor_scope.clone(), (r.position_anchor.clone(), r.item), r.position_area, r.position_visibility, r.try_order, r.options.clone(), r.contain_width, r.contain_height);
            let shape = (r.shape_outside.clone(), r.shape_margin.clone(), r.shape_threshold, attached, r.view_box.clone());
            let text = (r.unicode_bidi, r.tab_size, r.wrap_style, r.align_last, r.line_break, (r.hyphens, r.hyphen.clone(), r.hyphen_limits, r.justify, r.indent_rule, r.autospace), (r.text_orientation, r.text_combine), (r.contain, r.letter), r.emphasis.clone(), r.emphasis_position, r.ruby_under);
            (r.variation_settings.clone(), r.variant_caps.clone(), (r.optical_sizing, r.size_adjust, r.zoomed), r.synthesis, r.container_type, r.filter.is_some() || r.backdrop.is_some() || r.lifted.1, text, shape)
        };
        s == *o && rare(self) == rare(o)
    }
}

/// Słowo kluczowe wyliczenia `$t` z kursora `$c`.
macro_rules! kw {
    ($t:ident, $c:ident) => {
        $c.one_of($t::TABLE)
    };
}

const SIDES: [&str; 4] = ["top", "right", "bottom", "left"];

const SHORTHANDS: &[(&str, &[&str])] = &[
    ("margin", &["margin-top", "margin-right", "margin-bottom", "margin-left"]),
    ("padding", &["padding-top", "padding-right", "padding-bottom", "padding-left"]),
    ("inset", &["top", "right", "bottom", "left"]),
    ("scroll-margin", &["scroll-margin-top", "scroll-margin-right", "scroll-margin-bottom", "scroll-margin-left"]),
    ("scroll-padding", &["scroll-padding-top", "scroll-padding-right", "scroll-padding-bottom", "scroll-padding-left"]),
    ("overflow", &["overflow-x", "overflow-y"]),
    ("line-clamp", &["max-lines", "continue", "block-ellipsis"]),
    ("text-box", &["text-box-trim", "text-box-edge"]),
    ("gap", &["row-gap", "column-gap"]),
    ("contain-intrinsic-size", &["contain-intrinsic-width", "contain-intrinsic-height"]),
    ("columns", &["column-width", "column-count", "column-height"]),
    ("column-rule", &["column-rule-width", "column-rule-style", "column-rule-color"]),
    ("row-rule", &["row-rule-width", "row-rule-style", "row-rule-color"]),
    ("rule", &["column-rule", "row-rule"]),
    ("rule-width", &["column-rule-width", "row-rule-width"]),
    ("rule-style", &["column-rule-style", "row-rule-style"]),
    ("rule-color", &["column-rule-color", "row-rule-color"]),
    ("rule-break", &["column-rule-break", "row-rule-break"]),
    ("rule-visibility-items", &["column-rule-visibility-items", "row-rule-visibility-items"]),
    ("rule-inset", &["column-rule-inset", "row-rule-inset"]),
    ("rule-inset-start", &["column-rule-inset-start", "row-rule-inset-start"]),
    ("rule-inset-end", &["column-rule-inset-end", "row-rule-inset-end"]),
    ("rule-inset-cap", &["column-rule-inset-cap", "row-rule-inset-cap"]),
    ("rule-inset-junction", &["column-rule-inset-junction", "row-rule-inset-junction"]),
    ("column-rule-inset", &["column-rule-inset-cap", "column-rule-inset-junction"]),
    ("column-rule-inset-cap", &["column-rule-inset-cap-start", "column-rule-inset-cap-end"]),
    ("column-rule-inset-junction", &["column-rule-inset-junction-start", "column-rule-inset-junction-end"]),
    ("column-rule-inset-start", &["column-rule-inset-cap-start", "column-rule-inset-junction-start"]),
    ("column-rule-inset-end", &["column-rule-inset-cap-end", "column-rule-inset-junction-end"]),
    ("row-rule-inset", &["row-rule-inset-cap", "row-rule-inset-junction"]),
    ("row-rule-inset-cap", &["row-rule-inset-cap-start", "row-rule-inset-cap-end"]),
    ("row-rule-inset-junction", &["row-rule-inset-junction-start", "row-rule-inset-junction-end"]),
    ("row-rule-inset-start", &["row-rule-inset-cap-start", "row-rule-inset-junction-start"]),
    ("row-rule-inset-end", &["row-rule-inset-cap-end", "row-rule-inset-junction-end"]),
    ("border-width", &["border-top-width", "border-right-width", "border-bottom-width", "border-left-width"]),
    ("border-style", &["border-top-style", "border-right-style", "border-bottom-style", "border-left-style"]),
    ("border-color", &["border-top-color", "border-right-color", "border-bottom-color", "border-left-color"]),
    ("border", &["border-width", "border-style", "border-color", "border-image"]),
    ("border-top", &["border-top-width", "border-top-style", "border-top-color"]),
    ("border-right", &["border-right-width", "border-right-style", "border-right-color"]),
    ("border-bottom", &["border-bottom-width", "border-bottom-style", "border-bottom-color"]),
    ("border-left", &["border-left-width", "border-left-style", "border-left-color"]),
    ("border-radius", &["border-top-left-radius", "border-top-right-radius", "border-bottom-right-radius", "border-bottom-left-radius"]),
    ("outline", &["outline-width", "outline-style", "outline-color"]),
    (
        "background",
        &["background-color", "background-image", "background-position", "background-size", "background-repeat", "background-clip", "background-origin", "background-attachment"],
    ),
    ("mask", &["mask-image", "mask-position", "mask-size", "mask-repeat", "mask-clip", "mask-origin", "mask-composite", "mask-mode", "mask-border", "mask-border-mode"]),
    ("container", &["container-name", "container-type"]),
    ("offset", &["offset-position", "offset-path", "offset-distance", "offset-rotate", "offset-anchor"]),
    ("marker", &["marker-start", "marker-mid", "marker-end"]),
    ("list-style-type", &["list-style-type", "list-style-text"]),
    ("font", &["font-style", "font-weight", "font-stretch", "font-size", "line-height", "font-family", "font-variant", "font-kerning", "font-optical-sizing", "font-size-adjust", "font-palette", "font-feature-settings", "font-variation-settings"]),
    ("font-variant", &["font-variant-ligatures", "font-variant-caps", "font-variant-numeric", "font-variant-east-asian", "font-variant-position", "font-variant-alternates"]),
    ("list-style", &["list-style-type", "list-style-position", "list-style-image"]),
    ("text-wrap", &["white-space", "text-wrap-style"]),
    ("text-indent", &["text-indent", "-rf-indent-rule"]),
    ("text-stroke", &["text-stroke-width", "text-stroke-color"]),
    ("text-emphasis", &["text-emphasis-style", "text-emphasis-color"]),
    ("text-decoration", &["text-decoration-line", "text-decoration-color", "text-decoration-style", "text-decoration-thickness"]),
    ("flex", &["flex-grow", "flex-shrink", "flex-basis"]),
    ("flex-flow", &["flex-direction", "flex-wrap"]),
    ("place-content", &["align-content", "justify-content"]),
    ("place-items", &["align-items", "justify-items"]),
    ("place-self", &["align-self", "justify-self"]),
    ("position-try", &["position-try-order", "position-try-fallbacks"]),
    ("grid-row", &["grid-row-start", "grid-row-end"]),
    ("grid-column", &["grid-column-start", "grid-column-end"]),
    ("grid-area", &["grid-row", "grid-column"]),
    ("grid-template", &["grid-template-rows", "grid-template-columns", "grid-template-areas"]),
    ("grid", &["grid-template", "grid-auto-rows", "grid-auto-columns", "grid-auto-flow"]),
    ("transition", &["transition-property", "transition-duration", "transition-timing-function", "transition-delay", "transition-behavior"]),
    (
        "animation",
        &["animation-duration", "animation-timing-function", "animation-delay", "animation-iteration-count", "animation-direction", "animation-fill-mode", "animation-play-state", "animation-name", "animation-timeline", "animation-range-start", "animation-range-end"],
    ),
    ("animation-range", &["animation-range-start", "animation-range-end"]),
    ("scroll-timeline", &["scroll-timeline-name", "scroll-timeline-axis"]),
    ("view-timeline", &["view-timeline-name", "view-timeline-axis", "view-timeline-inset"]),
    ("grid-lanes", &["grid-template", "grid-auto-rows", "grid-auto-columns", "grid-lanes-direction"]),
];

/// Nazwy zastępcze, głównie historyczne.
pub(crate) const ALIASES: &[(&str, &str)] = &[
    ("font-width", "font-stretch"),
    ("word-wrap", "overflow-wrap"),
    ("page-break-before", "break-before"),
    ("page-break-after", "break-after"),
    ("page-break-inside", "break-inside"),
    ("column-break-before", "break-before"),
    ("column-break-after", "break-after"),
    ("column-break-inside", "break-inside"),
    ("grid-gap", "gap"),
    ("grid-row-gap", "row-gap"),
    ("grid-column-gap", "column-gap"),
    ("mask-box-image-source", "mask-border-source"),
    ("mask-box-image-slice", "mask-border-slice"),
    ("mask-box-image-width", "mask-border-width"),
    ("mask-box-image-outset", "mask-border-outset"),
    ("mask-box-image-repeat", "mask-border-repeat"),
];

/// Wymiary i rogi o nazwach logicznych: odpowiednik w piśmie poziomym i w pionowym albo krawędzie, które się w rogu schodzą.
const SIZES: &[(&str, &str, &str)] = &[
    ("inline-size", "width", "height"),
    ("block-size", "height", "width"),
    ("contain-intrinsic-inline-size", "contain-intrinsic-width", "contain-intrinsic-height"),
    ("contain-intrinsic-block-size", "contain-intrinsic-height", "contain-intrinsic-width"),
    ("min-inline-size", "min-width", "min-height"),
    ("min-block-size", "min-height", "min-width"),
    ("max-inline-size", "max-width", "max-height"),
    ("max-block-size", "max-height", "max-width"),
];

impl WritingMode {
    /// Czy wiersze stoją pionowo.
    pub fn vertical(self) -> bool {
        self != WritingMode::Horizontal
    }

    /// Fizyczne krawędzie: początek i koniec w poprzek wierszy, a potem wzdłuż nich, w piśmie od lewej.
    fn sides(self) -> [[&'static str; 2]; 2] {
        match self {
            WritingMode::Horizontal => [["top", "bottom"], ["left", "right"]],
            WritingMode::VerticalRl | WritingMode::SidewaysRl => [["right", "left"], ["top", "bottom"]],
            WritingMode::VerticalLr => [["left", "right"], ["top", "bottom"]],
            WritingMode::SidewaysLr => [["left", "right"], ["bottom", "top"]],
        }
    }
}

/// Fizyczna nazwa wymiaru albo rogu, która zależy od kierunku pisma elementu.
fn physical(name: &str, s: &Style) -> Option<&'static str> {
    // Wołane dla każdej deklaracji, więc prawie wszystkie nazwy odpadają po ostatniej literze.
    if !matches!(name.as_bytes().last(), Some(b'e' | b's')) {
        return None;
    }
    if name.ends_with("-size") {
        return SIZES.iter().find(|z| z.0 == name).map(|z| if s.writing_mode.vertical() { z.2 } else { z.1 });
    }
    let (block, inline) = name.strip_suffix("-radius")?.strip_prefix("border-")?.split_once('-')?;
    let end = |s: &str| [("start", false), ("end", true)].iter().find(|e| e.0 == s).map(|e| e.1 as usize);
    let sides = s.writing_mode.sides();
    let pair = [sides[0][end(block)?], sides[1][end(inline)? ^ s.rtl as usize]];
    let has = |side: &str| pair.contains(&side);
    Some(match (has("top"), has("left")) {
        (true, true) => "border-top-left-radius",
        (true, false) => "border-top-right-radius",
        (false, false) => "border-bottom-right-radius",
        (false, true) => "border-bottom-left-radius",
    })
}

/// Fizyczna nazwa właściwości, której nazwa zależy od kierunku pisma, np. `border-block-end-color`.
pub(crate) fn physical_name(name: &str, s: &Style) -> Option<String> {
    physical(name, s).map(String::from).or_else(|| flowing(name, s).filter(|sides| sides.len() == 1)?.pop())
}

fn expand(name: &str, f: &mut dyn FnMut(&'static str)) {
    if let Some((_, parts)) = SHORTHANDS.iter().find(|s| s.0 == name) {
        // Skrót może mieć tę samą nazwę co jego główna część.
        parts.iter().for_each(|p| if *p == name { f(p) } else { expand(p, f) });
    } else if let Some((n, _)) = longhand(name) {
        f(n);
    }
}

/// Właściwości, na które rozkłada się skrót. Zwykła właściwość daje samą siebie, a nieznana nic.
pub fn parts(name: &str) -> Vec<&'static str> {
    let mut out = Vec::new();
    expand(name, &mut |n| out.push(n));
    out
}

fn longhand(name: &str) -> Option<&'static (&'static str, bool)> {
    longhands().find(|l| l.0 == name)
}

/// Otoczenie, w którym liczymy wartości elementu.
pub struct Context<'a> {
    pub units: Units,
    pub parent: &'a Style,
    /// Krok, w którym skrót `all` ustawia tylko swoje właściwości. `None` ustawia wszystkie.
    pub step: Option<Step>,
}

/// Kolejność stosowania właściwości. Od wcześniejszych zależy znaczenie wartości w późniejszych.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Step {
    /// Kierunek pisma, od którego zależą nazwy logiczne, ciemny wariant kolorów i `zoom`.
    Mode,
    /// Font i kolor tekstu, czyli `em`, `ch` i `currentColor`.
    Font,
    /// Wysokość wiersza, czyli `lh`.
    Line,
    Rest,
}

impl Step {
    pub const ALL: [Step; 4] = [Step::Mode, Step::Font, Step::Line, Step::Rest];

    pub fn of(name: &str) -> Step {
        match name {
            "direction" | "writing-mode" | "-webkit-writing-mode" | "text-orientation" | "color-scheme" | "zoom" => Step::Mode,
            "color" => Step::Font,
            "line-height" => Step::Line,
            n if n.starts_with("font") => Step::Font,
            _ => Step::Rest,
        }
    }
}

/// Fizyczne odpowiedniki nazwy, która zależy od kierunku pisma: `margin-inline-start` to `margin-left`, a `margin-inline` to obie strony.
fn flowing(name: &str, s: &Style) -> Option<Vec<String>> {
    let (base, rest, inline) = ["-inline", "-block"].iter().find_map(|a| name.split_once(a).map(|(b, r)| (b, r, *a == "-inline")))?;
    let [start, end] = match (s.writing_mode.sides()[inline as usize], inline && s.rtl) {
        ([a, b], true) => [b, a],
        (sides, false) => sides,
    };
    let prefix = if base == "inset" { String::new() } else { format!("{base}-") };
    Some(match (rest.strip_prefix("-start"), rest.strip_prefix("-end")) {
        (Some(tail), _) => vec![format!("{prefix}{start}{tail}")],
        (_, Some(tail)) => vec![format!("{prefix}{end}{tail}")],
        _ => vec![format!("{prefix}{start}{rest}"), format!("{prefix}{end}{rest}")],
    })
}

/// Czy element, który zapowiada zmianę właściwości, tworzy kontekst nakładania i czy jest punktem odniesienia także dla `position: fixed`.
pub(crate) fn promise(name: &str) -> (bool, bool) {
    let fixed = matches!(name, "transform" | "translate" | "rotate" | "scale" | "perspective" | "transform-style" | "filter" | "backdrop-filter" | "contain" | "offset-path");
    (fixed || matches!(name, "opacity" | "position" | "z-index" | "clip-path" | "mask" | "mask-image" | "mix-blend-mode" | "isolation"), fixed)
}

/// Właściwości, które ustawia deklaracja o podanej nazwie w stylu `s`, bez pól pomocniczych.
pub(crate) fn targets(name: &str, s: &Style) -> Vec<&'static str> {
    let name = name.strip_prefix("-webkit-").unwrap_or(name);
    let name = ALIASES.iter().find(|a| a.0 == name).map_or(name, |a| a.1);
    let name = physical(name, s).unwrap_or(name);
    let mut out = match flowing(name, s) {
        Some(sides) => sides.iter().flat_map(|n| parts(n)).collect(),
        None => parts(name),
    };
    out.retain(|n| !HELPERS.contains(n) && !STILL.contains(n));
    out
}

pub(crate) fn inherits(name: &str) -> bool {
    longhand(name).map_or(name.starts_with("--"), |l| l.1)
}

/// Stosuje deklarację. `None` oznacza niepoprawną wartość: styl zostaje bez zmian.
pub fn apply(s: &mut Style, name: &str, value: &str, cx: &Context) -> Option<()> {
    // Brak tej nazwy odróżnia nas od starego Safari w `@supports`, którym Tailwind włącza zapasowe style.
    if name == "-webkit-hyphens" {
        return None;
    }
    if name == "-webkit-line-clamp" && let Ok(n) = value.trim().parse::<u32>() {
        return apply(s, "line-clamp", &format!("{n} -webkit-legacy"), cx);
    }
    let name = name.strip_prefix("-webkit-").unwrap_or(name);
    // Dawne `always` oznaczało podział tego, od czego wzięło nazwę.
    let value = match name {
        "page-break-before" | "page-break-after" if value.trim().eq_ignore_ascii_case("always") => "page",
        "column-break-before" | "column-break-after" if value.trim().eq_ignore_ascii_case("always") => "column",
        _ => value,
    };
    let name = ALIASES.iter().find(|a| a.0 == name).map_or(name, |a| a.1);
    let name = physical(name, s).unwrap_or(name);
    if let Some(sides) = flowing(name, s) {
        let (one, two) = match &sides[..] {
            [side] => return apply(s, side, value, cx),
            [one, two] => (one, two),
            _ => return None,
        };
        let mut c = Cur::new(value, cx.units);
        let first = token_text(&mut c)?;
        let whole = matches!(name, "border-inline" | "border-block");
        let second = if whole || c.done() { first } else { token_text(&mut c)? };
        let (first, second) = if whole { (value, value) } else { (first, second) };
        apply(s, one, first, cx)?;
        return apply(s, two, second, cx);
    }
    let word = value.trim();
    let wide = ["inherit", "initial", "unset", "revert", "revert-layer"].iter().find(|w| w.eq_ignore_ascii_case(word));
    if let Some(&wide) = wide {
        let initial = Style::initial(cx.units.zoom);
        let mut set = |n: &'static str| {
            let inherited = longhand(n).is_some_and(|l| l.1);
            let from = if wide == "inherit" || wide != "initial" && inherited { cx.parent } else { &initial };
            if MOVES.iter().any(|l| l.0 == n) {
                let none = Moves::default();
                let from = from.rare.moves.as_deref().unwrap_or(&none);
                if s.rare.moves.is_some() || *from != none {
                    s.moves().copy(n, from);
                }
            } else if RARE.iter().any(|l| l.0 == n) {
                Rc::make_mut(&mut s.rare).copy(n, &from.rare);
            } else {
                s.copy(n, from);
            }
        };
        if name == "all" {
            let own = |n: &str| !matches!(n, "direction" | "unicode-bidi") && cx.step.is_none_or(|s| Step::of(n) == s);
            longhands().filter(|l| own(l.0)).for_each(|l| set(l.0));
        } else {
            expand(name, &mut set);
        }
        return Some(());
    }
    let mut c = Cur::new(value, cx.units);
    let c = &mut c;
    /// Przypisuje pola dopiero, gdy cała wartość okazała się poprawna.
    macro_rules! set {
        ($($field:ident),+ = $v:expr) => {{
            let v = $v?;
            if !c.done() { return None; }
            set!(@ v, $($field),+);
        }};
        (@ $v:ident, $f:ident) => { s.$f = $v };
        (@ $v:ident, $a:ident, $b:ident) => { (s.$a, s.$b) = $v };
        (@ $v:ident, $a:ident, $b:ident, $c:ident) => { (s.$a, s.$b, s.$c) = $v };
        (@ $v:ident, $a:ident, $b:ident, $c:ident, $d:ident) => { [s.$a, s.$b, s.$c, s.$d] = $v };
    }
    match name {
        "color" => set!(color = color::raw(c).map(|r| r.color())),
        "color-scheme" => {
            let words: Vec<_> = std::iter::from_fn(|| c.ident()).collect();
            // `normal` leaves it to the page.
            set!(dark = Some(prefers(words.iter().map(|w| &**w)).unwrap_or(cx.units.dark)));
        }
        "font-family" => set!(font_family = families(c).map(list)),
        "font-size" => (s.font_size, s.absolute_size) = font_size(c, cx.parent)?,
        "font-weight" => set!(font_weight = font_weight(c, cx.parent.font_weight)),
        "font-style" => set!(italic = font_style(c)),
        "font" => {
            let (mut italic, mut weight, mut width, mut caps) = (false, 400, 100.0, None);
            while let Some(()) = c.attempt(|c| {
                if let Some(i) = font_style(c) {
                    italic |= i;
                } else if let Some(w) = font_weight(c, cx.parent.font_weight) {
                    weight = w;
                } else if c.keyword("small-caps") {
                    caps = list(vec![(font::tag(b"smcp"), 1)]);
                } else {
                    // Procentów skrót nie przyjmuje, bo to wielkość pisma.
                    width = c.clone().ident().and_then(|_| font::stretch(c))?;
                }
                Some(())
            }) {}
            let (size, absolute) = font_size(c, cx.parent)?;
            let em = if cx.step == Some(Step::Line) { s.font_size } else { size };
            let lh = if c.delim('/') { line_height(c, em)? } else { LineHeight::Normal };
            let family = families(c)?;
            if cx.step == Some(Step::Line) {
                s.line_height = lh;
                return Some(());
            }
            // Reszta ustawień fontu wraca do wartości początkowych.
            let (initial, mut r) = (Rare::default(), (*s.rare).clone());
            expand("font", &mut |n| r.copy(n, &initial));
            r.variant_caps = caps;
            if r != *s.rare {
                s.rare = Rc::new(r);
            }
            (s.italic, s.font_weight, s.font_stretch, s.line_height, s.font_family) = (italic, weight, width, lh, list(family));
            (s.font_size, s.absolute_size) = (size, absolute);
        }
        "font-stretch" => set!(font_stretch = font::stretch(c)),
        "locale" => set!(locale = c.string().map(|s| Some(&*s).filter(|s| !s.is_empty()).map(Rc::from))),
        "line-height" => set!(line_height = line_height(c, s.font_size)),
        "letter-spacing" => set!(letter_spacing = spacing(c)),
        "word-spacing" => set!(word_spacing = spacing(c)),
        // Nagłówek tabeli jest wyśrodkowany tylko wtedy, gdy nic nie ustawiło wyrównania wyżej.
        "text-align" if c.keyword("-internal-th") => {
            if s.text_align == TextAlign::Start {
                s.text_align = TextAlign::Center;
            }
        }
        "text-align" if c.keyword("match-parent") => {
            let p = cx.parent;
            s.text_align = match p.text_align {
                // The root has no parent to match.
                a if s.top_element => a,
                TextAlign::Start => if p.rtl { TextAlign::Right } else { TextAlign::Left },
                TextAlign::End => if p.rtl { TextAlign::Left } else { TextAlign::Right },
                a => a,
            };
        }
        "text-align" => set!(text_align = kw!(TextAlign, c)),
        "text-transform" => set!(text_transform = TextTransform::parse(c)),
        "text-indent" => {
            let (mut len, mut hanging, mut each) = (None, false, false);
            while !c.done() {
                match c.one_of(&[("hanging", true), ("each-line", false)]) {
                    Some(true) if !hanging => hanging = true,
                    Some(false) if !each => each = true,
                    None if len.is_none() => len = Some(c.len()?),
                    _ => return None,
                }
            }
            set!(text_indent = len);
            if s.rare.indent_rule != (hanging, each) {
                Rc::make_mut(&mut s.rare).indent_rule = (hanging, each);
            }
        }
        "text-shadow" => set!(text_shadow = shadows(c)),
        "white-space" => {
            set!(white_space = kw!(WhiteSpace, c));
            if s.rare.space_trim != 0 {
                Rc::make_mut(&mut s.rare).space_trim = 0;
            }
        }
        "text-wrap" => {
            let (mut mode, mut style) = (None, None);
            while !c.done() {
                match c.one_of(&[("nowrap", true), ("wrap", false)]) {
                    Some(v) if mode.is_none() => mode = Some(v),
                    None if style.is_none() => style = Some(kw!(WrapStyle, c)?),
                    _ => return None,
                }
            }
            Rc::make_mut(&mut s.rare).wrap_style = style.unwrap_or(WrapStyle::Auto);
            return apply(s, "text-wrap-mode", if mode == Some(true) { "nowrap" } else { "wrap" }, cx);
        }
        "text-wrap-mode" => {
            let nowrap = c.one_of(&[("nowrap", true), ("wrap", false)])?;
            s.white_space = match (s.white_space, nowrap) {
                (WhiteSpace::Normal, true) => WhiteSpace::Nowrap,
                (WhiteSpace::Nowrap, false) => WhiteSpace::Normal,
                (WhiteSpace::PreWrap, true) => WhiteSpace::Pre,
                (WhiteSpace::Pre, false) => WhiteSpace::PreWrap,
                (w, _) => w,
            };
        }
        "white-space-collapse" => {
            let nowrap = matches!(s.white_space, WhiteSpace::Nowrap | WhiteSpace::Pre);
            set!(white_space = c.one_of(&[
                ("collapse", if nowrap { WhiteSpace::Nowrap } else { WhiteSpace::Normal }),
                ("preserve", if nowrap { WhiteSpace::Pre } else { WhiteSpace::PreWrap }),
                ("preserve-breaks", WhiteSpace::PreLine),
                ("break-spaces", WhiteSpace::BreakSpaces),
            ]));
        }
        "word-break" => set!(word_break = kw!(WordBreak, c)),
        "overflow-wrap" => set!(overflow_wrap = kw!(OverflowWrap, c)),
        "visibility" => set!(visible, folded = c.one_of(&[("visible", (true, false)), ("hidden", (false, false)), ("collapse", (false, true))])),
        "cursor" => {
            let last = c.split_commas().pop()?;
            *c = last;
            set!(cursor = Some(kw!(Cursor, c).unwrap_or_else(|| {
                c.ident();
                Cursor::Default
            })));
        }
        "pointer-events" => set!(pointer_events = kw!(Pointing, c)),
        "user-select" => set!(selectable = c.ident().map(|i| i != "none")),
        "accent-color" => set!(accent = if c.keyword("auto") { Some(None) } else { color::parse(c).map(|p| Some(p.resolve(s.color))) }),
        "appearance" => set!(native = c.ident().map(|i| i != "none")),
        "list-style-type" => {
            let (kind, text) = list_type(c)?;
            s.list_style_type = kind;
            if s.rare.numbering != text {
                Rc::make_mut(&mut s.rare).numbering = text;
            }
        }
        "list-style-position" => set!(list_inside = c.one_of(&[("inside", true), ("outside", false)])),
        "list-style" => {
            let (mut kind, mut inside, mut img, mut none) = (None, false, Image::None, 0);
            while !c.done() {
                if c.keyword("none") {
                    none += 1;
                } else if let Some(i) = c.one_of(&[("inside", true), ("outside", false)]) {
                    inside = i;
                } else if let Some(i) = image(c).filter(|_| img == Image::None) {
                    img = i;
                } else if kind.is_none() {
                    kind = Some(list_type(c)?);
                } else {
                    return None;
                }
            }
            // `none` dotyczy znacznika i obrazu, o ile nie podano ich osobno.
            if none + kind.is_some() as i32 + (img != Image::None) as i32 > 2 {
                return None;
            }
            let (kind, text) = kind.unwrap_or((if none > 0 { ListStyle::None } else { ListStyle::Disc }, None));
            (s.list_style_type, s.list_inside) = (kind, inside);
            if s.rare.numbering != text || s.rare.list_image != img {
                let r = Rc::make_mut(&mut s.rare);
                (r.numbering, r.list_image) = (text, img);
            }
        }
        "border-collapse" => set!(border_collapse = c.one_of(&[("collapse", true), ("separate", false)])),
        "border-spacing" => set!(border_spacing = pair(c, |c| c.px())),
        "caption-side" => set!(caption_bottom = c.one_of(&[("top", false), ("bottom", true)])),
        "direction" => set!(rtl = c.one_of(&[("ltr", false), ("rtl", true)])),
        "writing-mode" => set!(writing_mode = kw!(WritingMode, c).or_else(|| {
            // Starsze nazwy z SVG i Internet Explorera.
            c.one_of(&[
                ("lr", WritingMode::Horizontal), ("lr-tb", WritingMode::Horizontal), ("rl", WritingMode::Horizontal), ("rl-tb", WritingMode::Horizontal),
                ("tb", WritingMode::VerticalRl), ("tb-rl", WritingMode::VerticalRl), ("tb-lr", WritingMode::VerticalLr),
            ])
        })),
        "display" => {
            let item = c.attempt(item_display);
            if s.rare.item != item.is_some() {
                Rc::make_mut(&mut s.rare).item = item.is_some();
            }
            set!(display = item.or_else(|| c.attempt(two_word_display)).or_else(|| kw!(Display, c)).or_else(|| c.one_of(&[("box", Display::FlowRoot), ("inline-box", Display::InlineBlock), ("run-in", Display::Block)])))
        }
        "position" => set!(position = kw!(Position, c)),
        "float" => set!(float = kw!(Float, c).or_else(|| c.one_of(&[("inline-start", if s.rtl { Float::Right } else { Float::Left }), ("inline-end", if s.rtl { Float::Left } else { Float::Right })]))),
        "clear" => set!(clear = kw!(Clear, c).or_else(|| c.one_of(&[("inline-start", if s.rtl { Clear::Right } else { Clear::Left }), ("inline-end", if s.rtl { Clear::Left } else { Clear::Right })]))),
        "z-index" => set!(z_index = if c.keyword("auto") { Some(None) } else { c.integer().map(Some) }),
        "overflow" => set!(overflow_x, overflow_y = pair(c, |c| kw!(Overflow, c))),
        "overflow-x" => set!(overflow_x = kw!(Overflow, c)),
        "overflow-y" => set!(overflow_y = kw!(Overflow, c)),
        "box-sizing" => set!(border_box = c.one_of(&[("border-box", true), ("content-box", false)])),
        "width" => set!(width = positive_size(c)),
        "height" => set!(height = positive_size(c)),
        "min-width" => set!(min_width = positive_size(c)),
        "min-height" => set!(min_height = positive_size(c)),
        "max-width" => set!(max_width = max_size(c)),
        "max-height" => set!(max_height = max_size(c)),
        "aspect-ratio" => {
            set!(aspect_ratio = {
                let auto = c.keyword("auto");
                let ratio = c.attempt(|c| {
                    let w = c.number()?;
                    let h = if c.delim('/') { c.number()? } else { 1.0 };
                    (w >= 0.0 && h >= 0.0).then_some((w, h))
                });
                let auto = auto || c.keyword("auto");
                (auto || ratio.is_some()).then(|| ratio.map(|size| Ratio { size, auto }))
            })
        }
        "top" => set!(top = size(c)),
        "right" => set!(right = size(c)),
        "bottom" => set!(bottom = size(c)),
        "left" => set!(left = size(c)),
        "inset" => set!(top, right, bottom, left = four(c, size)),
        "margin" => set!(margin_top, margin_right, margin_bottom, margin_left = four(c, size)),
        "margin-top" => set!(margin_top = size(c)),
        "margin-right" => set!(margin_right = size(c)),
        "margin-bottom" => set!(margin_bottom = size(c)),
        "margin-left" => set!(margin_left = size(c)),
        "padding" => set!(padding_top, padding_right, padding_bottom, padding_left = four(c, positive)),
        "padding-top" => set!(padding_top = positive(c)),
        "padding-right" => set!(padding_right = positive(c)),
        "padding-bottom" => set!(padding_bottom = positive(c)),
        "padding-left" => set!(padding_left = positive(c)),
        "border-width" => set!(border_top_width, border_right_width, border_bottom_width, border_left_width = four(c, line_width)),
        "border-style" => {
            set!(border_top_style, border_right_style, border_bottom_style, border_left_style = four(c, |c| kw!(BorderStyle, c)))
        }
        "border-color" => set!(border_top_color, border_right_color, border_bottom_color, border_left_color = four(c, color::parse)),
        "border-top-width" => set!(border_top_width = line_width(c)),
        "border-right-width" => set!(border_right_width = line_width(c)),
        "border-bottom-width" => set!(border_bottom_width = line_width(c)),
        "border-left-width" => set!(border_left_width = line_width(c)),
        "border-top-style" => set!(border_top_style = kw!(BorderStyle, c)),
        "border-right-style" => set!(border_right_style = kw!(BorderStyle, c)),
        "border-bottom-style" => set!(border_bottom_style = kw!(BorderStyle, c)),
        "border-left-style" => set!(border_left_style = kw!(BorderStyle, c)),
        "border-top-color" => set!(border_top_color = color::parse(c)),
        "border-right-color" => set!(border_right_color = color::parse(c)),
        "border-bottom-color" => set!(border_bottom_color = color::parse(c)),
        "border-left-color" => set!(border_left_color = color::parse(c)),
        "border-top" => set!(border_top_width, border_top_style, border_top_color = line(c)),
        "border-right" => set!(border_right_width, border_right_style, border_right_color = line(c)),
        "border-bottom" => set!(border_bottom_width, border_bottom_style, border_bottom_color = line(c)),
        "border-left" => set!(border_left_width, border_left_style, border_left_color = line(c)),
        "border" => {
            line(c)?;
            for side in SIDES {
                apply(s, &format!("border-{side}"), value, cx)?;
            }
            if s.rare.border_image.is_some() {
                Rc::make_mut(&mut s.rare).border_image = None;
            }
        }
        "border-top-left-radius" => set!(radius_tl = pair(c, positive)),
        "border-top-right-radius" => set!(radius_tr = pair(c, positive)),
        "border-bottom-right-radius" => set!(radius_br = pair(c, positive)),
        "border-bottom-left-radius" => set!(radius_bl = pair(c, positive)),
        "border-radius" => {
            set!(radius_tl, radius_tr, radius_br, radius_bl = radii(c))
        }
        "outline" => set!(outline_width, outline_style, outline_color = line(c)),
        "outline-width" => set!(outline_width = line_width(c)),
        "outline-style" => set!(outline_style = kw!(BorderStyle, c).or_else(|| c.keyword("auto").then_some(BorderStyle::Solid))),
        "outline-color" => set!(outline_color = color::parse(c).or_else(|| c.keyword("invert").then_some(Paint::Current))),
        // Obrys do wewnątrz: szerokość znamy dopiero po kaskadzie.
        "outline-offset" => set!(outline_offset = if c.keyword("inset") { Some(f32::NEG_INFINITY) } else { c.px() }),
        "background-color" => set!(bg_color = color::parse(c)),
        "background" => background(s, c)?,
        "box-shadow" => set!(box_shadow = shadows(c)),
        "opacity" => set!(opacity = c.channel(1.0).map(|o| o.clamp(0.0, 1.0))),
        "vertical-align" => {
            set!(vertical_align = c
                .one_of(&[
                    ("baseline", VAlign::Baseline),
                    ("sub", VAlign::Sub),
                    ("super", VAlign::Super),
                    ("text-top", VAlign::TextTop),
                    ("text-bottom", VAlign::TextBottom),
                    ("middle", VAlign::Middle),
                    ("top", VAlign::Top),
                    ("bottom", VAlign::Bottom),
                ])
                .or_else(|| c.len().map(VAlign::Len)))
        }
        "text-decoration-line" => set!(decoration_line = decoration_line(c)),
        "text-decoration-color" => set!(decoration_color = color::parse(c)),
        "text-decoration-style" => set!(decoration_style = kw!(LineStyle, c)),
        "text-decoration-thickness" => set!(decoration_thickness = thickness(c)),
        "text-decoration" => {
            let (mut l, mut col, mut st, mut th) = (0, Paint::Current, LineStyle::Solid, Thickness::Auto);
            while !c.done() {
                if let Some(v) = decoration_line(c) {
                    l |= v;
                } else if let Some(v) = kw!(LineStyle, c) {
                    st = v;
                } else if let Some(v) = color::parse(c) {
                    col = v;
                } else {
                    th = thickness(c)?;
                }
            }
            (s.decoration_line, s.decoration_color, s.decoration_style, s.decoration_thickness) = (l, col, st, th);
        }
        "text-overflow" => set!(ellipsis = if c.keyword("clip") { Some(None) } else if c.keyword("ellipsis") { Some(Some("…".into())) } else { one_line(c).map(|t| Some(t.into())) }),
        "text-box" => {
            let (mut trim, mut edge) = (None, None);
            if c.keyword("normal") {
                (trim, edge) = (Some(TextTrim::None), Some(None));
            }
            while !c.done() {
                if let Some(t) = trim.is_none().then(|| kw!(TextTrim, c)).flatten() {
                    trim = Some(t);
                } else {
                    edge = Some(edge.is_none().then(|| text_edge(c))??);
                }
            }
            let r = Rc::make_mut(&mut s.rare);
            (r.text_trim, r.text_edge) = (trim.unwrap_or(TextTrim::Both), edge.unwrap_or(None));
        }
        "line-clamp" => {
            let (mut lines, mut mark, mut carry) = (None, None, Continue::Collapse);
            if c.keyword("none") {
                (lines, mark, carry) = (Some((0, true)), Some(None), Continue::Normal);
            }
            while !c.done() {
                if c.keyword("-webkit-legacy") {
                    carry = (carry == Continue::Collapse && c.done()).then_some(Continue::Legacy)?;
                } else if let Some(m) = mark.is_none().then(|| c.attempt(block_ellipsis)).flatten() {
                    mark = Some(m);
                } else {
                    lines = Some(lines.is_none().then(|| max_lines(c))??);
                }
            }
            if carry != Continue::Normal && lines.is_none() && mark.is_none() {
                return None;
            }
            let r = Rc::make_mut(&mut s.rare);
            (r.max_lines, r.carry, r.block_ellipsis) = (lines.unwrap_or((0, true)), carry, mark.unwrap_or_else(|| Some("…".into())));
        }
        "flex-direction" => set!(flex_direction = kw!(FlexDirection, c)),
        "flex-wrap" => set!(flex_wrap = kw!(FlexWrap, c)),
        "flex-flow" => {
            while !c.done() {
                if let Some(d) = kw!(FlexDirection, c) {
                    s.flex_direction = d;
                } else {
                    s.flex_wrap = kw!(FlexWrap, c)?;
                }
            }
        }
        "flex-grow" => set!(flex_grow = c.number().filter(|n| *n >= 0.0)),
        "flex-shrink" => set!(flex_shrink = c.number().filter(|n| *n >= 0.0)),
        "flex-basis" => set!(flex_basis = flex_basis(c)),
        "flex" => {
            set!(flex_grow, flex_shrink, flex_basis = {
                if c.keyword("none") {
                    Some((0.0, 0.0, Size::Auto))
                } else {
                    let (mut nums, mut basis) = (None, None);
                    while !c.done() {
                        if nums.is_none()
                            && let Some(g) = c.number()
                        {
                            nums = Some((g, c.number().unwrap_or(1.0)));
                        } else {
                            basis = Some(flex_basis(c).filter(|_| basis.is_none())?);
                        }
                    }
                    // `flex: 1` zeruje bazę, a `flex: auto` ustawia rozciąganie.
                    let (g, sh) = nums.unwrap_or((1.0, 1.0));
                    Some((g, sh, basis.unwrap_or(Size::Len(Len::pct(-0.0)))))
                }
            })
        }
        "order" => set!(order = c.integer()),
        "justify-content" => set!(justify_content = align(c)),
        "justify-items" => set!(justify_items = align(c)),
        "justify-self" => set!(justify_self = align(c)),
        "align-content" => {
            // Treść bloku, która się nie mieści, domyślnie zostaje przy początku, więc tylko tu `unsafe` coś zmienia.
            let forced = c.clone().keyword("unsafe");
            set!(align_content = align(c).map(|a| match a {
                Align::Center if forced => Align::UnsafeCenter,
                Align::End | Align::FlexEnd if forced => Align::UnsafeEnd,
                a => a,
            }))
        }
        "align-items" => set!(align_items = upright(c)),
        "align-self" => set!(align_self = upright(c)),
        "place-content" => set!(align_content, justify_content = both_aligns(c)),
        "place-items" => set!(align_items, justify_items = both_aligns(c)),
        "place-self" => set!(align_self, justify_self = both_aligns(c)),
        "row-gap" => set!(row_gap = gap(c)),
        "column-gap" => set!(column_gap = gap(c)),
        "gap" => set!(row_gap, column_gap = pair(c, gap)),
        "grid-template-columns" => set!(grid_columns = tracks(c).map(Rc::new)),
        "grid-template-rows" => set!(grid_rows = tracks(c).map(Rc::new)),
        "grid-template-areas" => {
            if c.keyword("none") {
                set!(grid_areas = Some(None));
            } else {
                let mut rows = Vec::new();
                while let Some(r) = c.string() {
                    rows.push(area_row(&r));
                }
                set!(grid_areas = areas(rows));
            }
        }
        "grid-template" => grid_template(s, c)?,
        "grid" => grid(s, c)?,
        "grid-lanes" => grid_lanes(s, c)?,
        "grid-auto-columns" => set!(grid_auto_columns = sizes(c)),
        "grid-auto-rows" => set!(grid_auto_rows = sizes(c)),
        "grid-lanes-direction" => {
            let normal = c.keyword("normal");
            set!(grid_lanes = if normal { Some(Lanes::default()) } else { Some(lanes(c)).filter(|l| *l != Lanes::default()) })
        }
        "grid-lanes-pack" => set!(lanes_dense = c.one_of(&[("normal", false), ("dense", true)])),
        "fit-tolerance" => set!(fit_tolerance = c.one_of(&[("normal", None), ("infinite", Some(Len::px(f32::INFINITY)))]).or_else(|| positive(c).map(Some))),
        "grid-auto-flow" => {
            let mut flow = (false, false);
            while !c.done() {
                let (column, dense) = c.one_of(&[("row", (false, false)), ("column", (true, false)), ("dense", (false, true))])?;
                flow = (flow.0 | column, flow.1 | dense);
            }
            s.grid_flow = flow;
        }
        "grid-row-start" => set!(grid_row_start = grid_line(c)),
        "grid-row-end" => set!(grid_row_end = grid_line(c)),
        "grid-column-start" => set!(grid_column_start = grid_line(c)),
        "grid-column-end" => set!(grid_column_end = grid_line(c)),
        "grid-row" => set!(grid_row_start, grid_row_end = grid_lines(c, 2).map(|l| pair_of(&l))),
        "grid-column" => set!(grid_column_start, grid_column_end = grid_lines(c, 2).map(|l| pair_of(&l))),
        "grid-area" => {
            let l = grid_lines(c, 4)?;
            let or = |i: usize, from: usize| l.get(i).cloned().unwrap_or_else(|| named_or_auto(&l[from.min(l.len() - 1)]));
            (s.grid_row_start, s.grid_column_start) = (l[0].clone(), or(1, 0));
            (s.grid_row_end, s.grid_column_end) = (or(2, 0), or(3, 1));
        }
        "table-layout" => set!(table_fixed = c.one_of(&[("auto", false), ("fixed", true)])),
        "transform" => set!(transform = transforms(c)),
        "translate" => {
            set!(translate = if c.keyword("none") { Some(None) } else { Some(Some(Transform::Translate(c.len()?, c.len().unwrap_or(Len::ZERO), c.px().unwrap_or(0.0)))) });
        }
        "rotate" => {
            if c.keyword("none") {
                set!(rotate = Some(None));
                return Some(());
            }
            // Oś najpierw, bo jej zero wygląda jak kąt.
            let axis = |c: &mut Cur| c.one_of(&[("x", [1.0, 0.0, 0.0]), ("y", [0.0, 1.0, 0.0]), ("z", [0.0, 0.0, 1.0])]).or_else(|| c.attempt(|c| Some([c.number()?, c.number()?, c.number()?])));
            let (before, angle) = (axis(c), c.angle()?);
            set!(rotate = Some(Some(Transform::Rotate(before.or_else(|| axis(c)).unwrap_or([0.0, 0.0, 1.0]), angle))));
        }
        "scale" => {
            if c.keyword("none") {
                set!(scale = Some(None));
                return Some(());
            }
            let (x, y) = pair(c, |c| c.channel(1.0))?;
            set!(scale = Some(Some(Transform::Scale([x, y, c.channel(1.0).unwrap_or(1.0)]))));
        }
        "transform-origin" => {
            let (x, y) = place(c, 2)?;
            set!(transform_origin = Some(Some((x, y, c.px().unwrap_or(0.0)))));
        }
        "object-fit" => set!(object_fit = kw!(ObjectFit, c)),
        "object-position" => set!(object_position = position(c)),
        "content" => set!(content = content(c)),
        "quotes" => set!(quotes = quotes(c)),
        "counter-reset" => set!(counter_reset = counters(c, 0)),
        "counter-set" => set!(counter_set = counters(c, 0)),
        "counter-increment" => set!(counter_increment = counters(c, 1)),
        "clip" => set!(clip = if c.keyword("auto") { Some(None) } else { clip_rect(c).map(Some) }),
        _ => rare(s, name, c)?,
    }
    Some(())
}

/// Właściwości z `Rare`.
fn rare(s: &mut Style, name: &str, c: &mut Cur) -> Option<()> {
    /// Kopię wspólnego obiektu robi dopiero poprawna i nowa wartość.
    macro_rules! set {
        ($field:ident = $v:expr) => {{
            let v = $v?;
            if !c.done() { return None; }
            if s.rare.$field != v {
                Rc::make_mut(&mut s.rare).$field = v;
            }
        }};
        ($($field:ident),+ = $v:expr) => {{
            let v = $v?;
            c.done().then_some(())?;
            let r = Rc::make_mut(&mut s.rare);
            [$(r.$field),+] = v;
        }};
    }
    let alpha = |c: &mut Cur| c.channel(1.0).map(|o| o.clamp(0.0, 1.0));
    // Długości w SVG mogą nie mieć jednostki.
    let length = |c: &mut Cur| c.number().map(Len::px).or_else(|| c.len());
    let boxes = |c: &mut Cur| kw!(RefBox, c).filter(|b| !matches!(b, RefBox::Margin | RefBox::Half));
    if let Some(i) = font::VARIANTS.iter().position(|v| v.0 == name) {
        let v = list(font::variant(c, i)?);
        let r = Rc::make_mut(&mut s.rare);
        *[&mut r.variant_ligatures, &mut r.variant_caps, &mut r.variant_numeric, &mut r.variant_east_asian, &mut r.variant_position][i] = v;
        return c.done().then_some(());
    }
    match name {
        n if timing::moves(n) => {
            let mut m = s.rare.moves.as_deref().cloned().unwrap_or_default();
            timing::apply(&mut m, name, c)?;
            c.done().then_some(())?;
            if s.rare.moves.is_some() || m != Moves::default() {
                *s.moves() = m;
            }
        }
        "list-style-image" => set!(list_image = image(c)),
        "perspective" => set!(perspective = if c.keyword("none") { Some(None) } else { positive_px(c).map(Some) }),
        "perspective-origin" => set!(perspective_origin = position(c)),
        "transform-box" => set!(transform_box = kw!(TransformBox, c)),
        "transform-style" => set!(preserve = c.one_of(&[("flat", false), ("preserve-3d", true)])),
        "backface-visibility" => set!(hide_back = c.one_of(&[("visible", false), ("hidden", true)])),
        "will-change" => {
            let mut v = ((false, false), false);
            for mut part in c.split_commas() {
                let name = part.ident()?.to_ascii_lowercase();
                let (context, fixed) = promise(&name);
                let effect = matches!(&*name, "opacity" | "filter" | "backdrop-filter" | "clip-path" | "mask" | "mask-image" | "mix-blend-mode");
                v = ((v.0.0 || context, v.0.1 || fixed), v.1 || effect);
            }
            set!(will = Some(v))
        }
        "font-variant" => {
            let v = font::variants(c)?;
            let r = Rc::make_mut(&mut s.rare);
            [r.variant_ligatures, r.variant_caps, r.variant_numeric, r.variant_east_asian, r.variant_position] = v.map(list);
            r.alternates = (None, false);
        }
        "font-variant-alternates" => {
            let (named, old) = font::alternates(c)?;
            Rc::make_mut(&mut s.rare).alternates = (list(named), old);
        }
        "font-feature-settings" => set!(feature_settings = font::feature_settings(c).map(list)),
        "font-variation-settings" => set!(variation_settings = font::variation_settings(c).map(list)),
        "font-kerning" => set!(kerning = c.one_of(&[("auto", true), ("normal", true), ("none", false)])),
        "text-rendering" => {
            set!(optimize_speed = c.one_of(&[("auto", false), ("optimizespeed", true), ("optimizelegibility", false), ("geometricprecision", false)]))
        }
        "contain" => {
            let mut v = Contain::NONE;
            while !c.done() {
                match c.ident()?.to_ascii_lowercase().as_str() {
                    "none" => continue,
                    "strict" => (v.layout, v.paint, v.style, v.size) = (true, true, true, true),
                    "content" => (v.layout, v.paint, v.style) = (true, true, true),
                    "layout" => v.layout = true,
                    "paint" => v.paint = true,
                    "size" => v.size = true,
                    "inline-size" => v.inline = true,
                    "style" => v.style = true,
                    _ => return None,
                }
                v.any = true;
            }
            set!(contain = Some(v))
        }
        "text-emphasis-style" => set!(emphasis = emphasis(c)),
        "image-rendering" => set!(rendering = kw!(Rendering, c)),
        "caret-color" => set!(caret_color = color::parse(c).or_else(|| c.keyword("auto").then_some(Paint::Current))),
        "text-emphasis-color" => set!(emphasis_color = color::parse(c)),
        "text-emphasis" => {
            let (mut style, mut paint) = (None, None);
            while !c.done() {
                if let (None, Some(v)) = (&style, emphasis(c)) {
                    style = Some(v);
                } else {
                    paint = Some(color::parse(c).filter(|_| paint.is_none())?);
                }
            }
            set!(emphasis = Some(style.unwrap_or(Emphasis::None)));
            set!(emphasis_color = Some(paint.unwrap_or(Paint::Current)));
        }
        "text-emphasis-position" if c.keyword("auto") => set!(emphasis_position = Some(None)),
        "text-emphasis-position" => {
            let (mut under, mut left) = (None, None);
            while !c.done() {
                if let (None, Some(v)) = (under, c.one_of(&[("over", false), ("under", true)])) {
                    under = Some(v);
                } else {
                    left = Some(c.one_of(&[("right", false), ("left", true)]).filter(|_| left.is_none())?);
                }
            }
            set!(emphasis_position = Some(Some((under?, left.unwrap_or(false)))));
        }
        // Dawne nazwy `before` i `after` mają nadal przedrostek `-webkit-`.
        "ruby-position" => set!(ruby_under = c.one_of(&[("over", false), ("under", true), ("before", false), ("after", true), ("alternate", false)])),
        "text-orientation" => set!(text_orientation = kw!(TextOrientation, c).or_else(|| c.one_of(&[("sideways-right", TextOrientation::Sideways), ("vertical-right", TextOrientation::Mixed)]))),
        "text-combine-upright" | "text-combine" => {
            set!(text_combine = c.one_of(&[("none", 0), ("all", u8::MAX), ("horizontal", u8::MAX)]).or_else(|| {
                c.keyword("digits").then_some(())?;
                Some(c.integer().unwrap_or(2)).filter(|n| (2..=4).contains(n)).map(|n| n as u8)
            }))
        }
        "font-optical-sizing" => set!(optical_sizing = c.one_of(&[("auto", true), ("none", false)])),
        "font-palette" => set!(palette = font::palette(c)),
        "font-size-adjust" => set!(size_adjust = font::adjust(c)),
        "font-synthesis" => set!(synthesis = synthesis(c)),
        "font-synthesis-weight" | "font-synthesis-style" | "font-synthesis-small-caps" => {
            let mut v = s.rare.synthesis;
            v[match name { "font-synthesis-weight" => 0, "font-synthesis-style" => 1, _ => 2 }] = c.one_of(&[("auto", true), ("none", false)])?;
            set!(synthesis = Some(v))
        }
        "fill" => set!(fill = fill(c)),
        "fill-opacity" => set!(fill_opacity = alpha(c)),
        "fill-rule" => set!(fill_even_odd = c.one_of(&[("nonzero", false), ("evenodd", true)])),
        "clip-rule" => set!(clip_even_odd = c.one_of(&[("nonzero", false), ("evenodd", true)])),
        "color-interpolation-filters" => set!(filter_linear = c.one_of(&[("auto", true), ("linearrgb", true), ("srgb", false)])),
        "stroke" => set!(stroke = fill(c)),
        "stroke-opacity" => set!(stroke_opacity = alpha(c)),
        "stroke-width" => set!(stroke_width = length(c)),
        "stroke-linecap" => set!(line_cap = kw!(LineCap, c)),
        "stroke-linejoin" => set!(line_join = kw!(LineJoin, c).or_else(|| c.ident().map(|_| LineJoin::Miter))),
        "stroke-miterlimit" => set!(miter_limit = c.number().filter(|n| *n >= 1.0)),
        "stroke-dasharray" => {
            let mut v = Vec::new();
            if !c.keyword("none") {
                while !c.done() {
                    v.push(length(c)?);
                    c.comma();
                }
            }
            set!(dashes = Some(list(v)))
        }
        "stroke-dashoffset" => set!(dash_offset = length(c)),
        "paint-order" => {
            let first = c.ident()?.eq_ignore_ascii_case("stroke");
            while c.ident().is_some() {}
            set!(stroke_first = Some(first))
        }
        "shape-rendering" => set!(crisp = c.ident().map(|i| i.eq_ignore_ascii_case("crispEdges") || i.eq_ignore_ascii_case("optimizeSpeed"))),
        "text-anchor" => set!(text_anchor = kw!(TextAnchor, c)),
        "marker-start" => set!(marker_start = reference(c)),
        "marker-mid" => set!(marker_mid = reference(c)),
        "marker-end" => set!(marker_end = reference(c)),
        "marker" => {
            let v = reference(c)?;
            let r = Rc::make_mut(&mut s.rare);
            (r.marker_start, r.marker_mid, r.marker_end) = (v.clone(), v.clone(), v);
        }
        "text-fill-color" => set!(text_fill = color::parse(c).map(Some)),
        "text-wrap-style" => set!(wrap_style = kw!(WrapStyle, c)),
        "unicode-bidi" => set!(unicode_bidi = kw!(UnicodeBidi, c)),
        "text-align-last" => set!(align_last = if c.keyword("auto") { Some(None) } else { kw!(TextAlign, c).map(Some) }),
        "line-break" => set!(line_break = kw!(LineBreak, c)),
        "hyphens" => set!(hyphens = kw!(Hyphens, c)),
        "text-justify" => set!(justify = c.one_of(&[("distribute", TextJustify::InterCharacter)]).or_else(|| kw!(TextJustify, c))),
        "text-autospace" => set!(autospace = autospace(c)),
        "hyphenate-character" => set!(hyphen = if c.keyword("auto") { Some(None) } else { c.string().map(|s| Some((&*s).into())) }),
        "hyphenate-limit-chars" => {
            let mut one = || if c.keyword("auto") { Some(None) } else { c.number().filter(|n| *n >= 0.0 && n.fract() == 0.0).map(|n| Some(n.min(255.0) as u8)) };
            let word = one()?;
            let before = one();
            let after = one().or(before);
            set!(hyphen_limits = Some([word.unwrap_or(5), before.flatten().unwrap_or(2), after.flatten().unwrap_or(2)]));
        }
        "tab-size" => set!(tab_size = c.number().map(|n| (n, false)).or_else(|| Some((c.len()?.resolve(0.0), true))).filter(|t| t.0 >= 0.0)),
        "text-underline-offset" => {
            let em = c.units.em;
            set!(underline_offset = if c.keyword("auto") { Some(None) } else { c.len().map(|l| Some(l.resolve(em))) })
        }
        "text-underline-position" if c.keyword("auto") => set!(underline_position = Some((UnderlineAt::Auto, None))),
        "text-underline-position" => {
            let (mut at, mut right) = (None, None);
            while !c.done() {
                if let (None, Some(v)) = (at, c.one_of(&[("under", UnderlineAt::Under), ("from-font", UnderlineAt::Font)])) {
                    at = Some(v);
                } else if let (None, Some(v)) = (right, c.one_of(&[("left", false), ("right", true)])) {
                    right = Some(v);
                } else {
                    return None;
                }
            }
            set!(underline_position = Some((at.unwrap_or(UnderlineAt::Auto), right)))
        }
        "text-decoration-inset" if c.keyword("auto") => set!(decoration_inset = Some(None)),
        "text-decoration-inset" => {
            let start = c.len()?;
            let end = if c.done() { start.clone() } else { c.len()? };
            set!(decoration_inset = Some(Some((start, end))))
        }
        "text-decoration-skip-spaces" if c.keyword("none") => set!(skip_spaces = Some(SkipSpaces::Edges(false, false))),
        "text-decoration-skip-spaces" if c.keyword("all") => set!(skip_spaces = Some(SkipSpaces::All)),
        "text-decoration-skip-spaces" => {
            let (mut start, mut end) = (false, false);
            while !c.done() {
                let edge = if c.keyword("start") { &mut start } else if c.keyword("end") { &mut end } else { return None };
                if std::mem::replace(edge, true) {
                    return None;
                }
            }
            set!(skip_spaces = Some(SkipSpaces::Edges(start, end)))
        }
        "text-decoration-skip-ink" => set!(skip_ink = c.one_of(&[("auto", true), ("all", true), ("none", false)])),
        "text-stroke-width" => set!(text_stroke = line_width(c)),
        "text-stroke-color" => set!(text_stroke_color = color::parse(c)),
        "text-stroke" => {
            let (mut w, mut col) = (0.0, Paint::Current);
            while !c.done() {
                if let Some(v) = c.attempt(line_width) { w = v } else { col = color::parse(c)? }
            }
            let r = Rc::make_mut(&mut s.rare);
            (r.text_stroke, r.text_stroke_color) = (w, col);
        }
        "background-image" => set!(bg_image = commas(c, image)),
        "background-position" => set!(bg_position = commas(c, position)),
        "background-position-x" | "background-position-y" => {
            let axis = commas(c, |c| {
                let edge = c.one_of(&[("left", 0.0), ("top", 0.0), ("center", 0.5), ("right", 1.0), ("bottom", 1.0)]);
                match (edge, c.len()) {
                    (None, l) => l,
                    (Some(e), None) => Some(Len::pct(e)),
                    (Some(0.0), l) => l,
                    (Some(_), l) => l.map(Len::from_end),
                }
            })??;
            let old = s.rare.bg_position.clone().unwrap_or_else(|| [(Len::ZERO, Len::ZERO)].into());
            let v = (0..axis.len().max(old.len())).map(|i| {
                let (o, v) = (old[i % old.len()].clone(), axis[i % axis.len()].clone());
                if name.ends_with('x') { (v, o.1) } else { (o.0, v) }
            });
            set!(bg_position = Some(list(v.collect())))
        }
        "background-size" => set!(bg_size = commas(c, bg_size)),
        "background-repeat" => set!(bg_repeat = commas(c, bg_repeat)),
        "background-clip" => set!(bg_clip = commas(c, clip_box)),
        "background-origin" => set!(bg_origin = commas(c, |c| layer_box(c).filter(|b| *b != BgBox::Text))),
        "background-attachment" => set!(bg_attach = commas(c, |c| kw!(Attach, c))),
        "background-blend-mode" => set!(bg_blend = commas(c, |c| kw!(Blend, c))),
        "border-image" | "border-image-source" | "border-image-slice" | "border-image-width" | "border-image-outset" | "border-image-repeat" => {
            let v = border_image(s.rare.border_image.as_deref(), BorderImage::default(), &name["border-image".len()..], c)?;
            set!(border_image = Some(v.map(Rc::new)))
        }
        "mask-border" => {
            // The mode may stand anywhere in the shorthand.
            let (mut text, mut luminance) = (String::new(), false);
            while !c.done() {
                if let Some(v) = c.one_of(&[("alpha", false), ("luminance", true)]) {
                    luminance = v;
                } else {
                    text = format!("{text} {}", if c.delim('/') { "/" } else { token_text(c)? });
                }
            }
            let v = border_image(None, BorderImage::mask(), "", &mut Cur::new(&text, c.units))?;
            let r = Rc::make_mut(&mut s.rare);
            (r.mask_border, r.mask_border_luminance) = (v.map(Rc::new), luminance);
        }
        "mask-border-source" | "mask-border-slice" | "mask-border-width" | "mask-border-outset" | "mask-border-repeat" => {
            let v = border_image(s.rare.mask_border.as_deref(), BorderImage::mask(), &name["mask-border".len()..], c)?;
            set!(mask_border = Some(v.map(Rc::new)))
        }
        "mask-border-mode" => set!(mask_border_luminance = c.one_of(&[("alpha", false), ("luminance", true)])),
        // The old name always masks the middle too.
        "mask-box-image" => {
            let v = border_image(None, BorderImage::mask(), "", c)?;
            set!(mask_border = Some(v.map(|v| Rc::new(BorderImage { fill: true, ..v }))))
        }
        "filter" => set!(filter = filters(c)),
        "backdrop-filter" => set!(backdrop = filters(c)),
        "mix-blend-mode" => set!(blend = kw!(Blend, c)),
        "isolation" => set!(isolate = c.one_of(&[("auto", false), ("isolate", true)])),
        "clip-path" => set!(clip_path = clip_path(c)),
        "zoom" => set!(zoom = if c.keyword("normal") || c.keyword("reset") {
            Some(1.0)
        } else {
            // Old pages write zero for no change.
            c.number().or_else(|| c.percent()).filter(|v| *v >= 0.0).map(|v| if v == 0.0 { 1.0 } else { v })
        }),
        "offset-path" => set!(offset_path = offset_path(c)),
        "offset-distance" => set!(offset_distance = c.len()),
        "offset-rotate" => set!(offset_rotate = offset_rotate(c)),
        "offset-anchor" => set!(offset_anchor = if c.keyword("auto") { Some(None) } else { position(c).map(Some) }),
        "offset-position" => set!(offset_position = offset_position(c)),
        "offset" => {
            let at = c.attempt(offset_position);
            let path = c.attempt(offset_path);
            let (mut far, mut turn) = (None, None);
            while path.is_some() && !c.done() {
                if far.is_none() && let Some(v) = c.attempt(|c| c.len()) {
                    far = Some(v);
                } else if turn.is_none() && let Some(v) = c.attempt(offset_rotate) {
                    turn = Some(v);
                } else {
                    break;
                }
            }
            let anchor = if !c.delim('/') { None } else if c.keyword("auto") { None } else { Some(position(c)?) };
            if !c.done() || at.is_none() && path.is_none() {
                return None;
            }
            let r = Rc::make_mut(&mut s.rare);
            r.offset_position = at.flatten();
            r.offset_path = path.flatten();
            r.offset_distance = far.unwrap_or(Len::ZERO);
            r.offset_rotate = turn.unwrap_or(Turn { auto: true, angle: 0.0 });
            r.offset_anchor = anchor;
        }
        "object-view-box" => set!(view_box = if c.keyword("none") {
            Some(None)
        } else if let Figure::Inset(sides, _) = figure(c)? {
            Some(Some(Rc::new(sides)))
        } else {
            None
        }),
        "shape-outside" => set!(shape_outside = shape_outside(c)),
        "scroll-margin" => set!(scroll_margin_top, scroll_margin_right, scroll_margin_bottom, scroll_margin_left = four(c, |c| c.px())),
        "scroll-margin-top" => set!(scroll_margin_top = c.px()),
        "scroll-margin-right" => set!(scroll_margin_right = c.px()),
        "scroll-margin-bottom" => set!(scroll_margin_bottom = c.px()),
        "scroll-margin-left" => set!(scroll_margin_left = c.px()),
        "scroll-padding" => set!(scroll_padding_top, scroll_padding_right, scroll_padding_bottom, scroll_padding_left = four(c, clear)),
        "scroll-padding-top" => set!(scroll_padding_top = clear(c)),
        "scroll-padding-right" => set!(scroll_padding_right = clear(c)),
        "scroll-padding-bottom" => set!(scroll_padding_bottom = clear(c)),
        "scroll-padding-left" => set!(scroll_padding_left = clear(c)),
        "scrollbar-width" => set!(scrollbar_none = c.one_of(&[("auto", false), ("thin", false), ("none", true)])),
        "anchor-name" => set!(anchor_name = anchor::names(c)),
        "anchor-scope" => set!(anchor_scope = anchor::reach(c)),
        "position-anchor" => set!(position_anchor = anchor::target(c)),
        "position-area" => set!(position_area = anchor::area(c)),
        "position-visibility" => set!(position_visibility = anchor::visibility(c)),
        "position-try-fallbacks" => set!(try_fallbacks = anchor::fallbacks(c)),
        "position-try-order" => set!(try_order = anchor::order(c)),
        "position-try" => {
            let order = c.attempt(anchor::order).unwrap_or(anchor::Order::Normal);
            let list = anchor::fallbacks(c)?;
            let r = Rc::make_mut(&mut s.rare);
            (r.try_order, r.try_fallbacks) = (order, list);
        }
        "overflow-clip-margin" => {
            let (mut which, mut by) = (None, None);
            while !c.done() {
                if which.is_none() && let Some(b) = figure_box(c).filter(|b| *b != BgBox::Half) {
                    which = Some(b);
                } else {
                    by = Some(c.px().filter(|_| by.is_none())?);
                }
            }
            set!(clip_margin = (which.is_some() || by.is_some()).then(|| (which.unwrap_or(BgBox::Padding), by.unwrap_or(0.0))))
        }
        "shape-margin" => set!(shape_margin = positive(c)),
        "shape-image-threshold" => set!(shape_threshold = alpha(c)),
        "stop-color" => set!(stop_color = color::parse(c)),
        "stop-opacity" => set!(stop_opacity = alpha(c)),
        "x" => set!(svg_x = c.len().map(Some)),
        "y" => set!(svg_y = c.len().map(Some)),
        "cx" => set!(svg_cx = c.len().map(Some)),
        "cy" => set!(svg_cy = c.len().map(Some)),
        "r" => set!(svg_r = positive(c).map(Some)),
        "rx" => set!(svg_rx = if c.keyword("auto") { Some(None) } else { positive(c).map(Some) }),
        "ry" => set!(svg_ry = if c.keyword("auto") { Some(None) } else { positive(c).map(Some) }),
        "flood-color" => set!(flood_color = color::parse(c)),
        "flood-opacity" => set!(flood_opacity = alpha(c)),
        "lighting-color" => set!(lighting_color = color::parse(c)),
        "dominant-baseline" | "alignment-baseline" => {
            // Przybliżenia dla typowych krojów, bo metryk fontu tu nie znamy.
            let v = c.one_of(&[
                ("middle", 0.26), ("central", 0.36), ("mathematical", 0.36), ("hanging", 0.73), ("text-before-edge", 0.9), ("text-top", 0.9),
                ("ideographic", -0.21), ("text-after-edge", -0.21), ("text-bottom", -0.21),
            ]);
            set!(baseline = v.or_else(|| c.ident().map(|_| 0.0)))
        }
        "mask-image" => set!(mask_image = commas(c, image)),
        "mask-position" => set!(mask_position = commas(c, position)),
        "mask-size" => set!(mask_size = commas(c, bg_size)),
        "mask-repeat" => set!(mask_repeat = commas(c, bg_repeat)),
        "mask-clip" => set!(mask_clip = commas(c, |c| if c.keyword("no-clip") { Some(None) } else { boxes(c).map(Some) })),
        "mask-origin" => set!(mask_origin = commas(c, boxes)),
        "mask-composite" => set!(mask_composite = commas(c, composite)),
        "mask-mode" => set!(mask_mode = commas(c, mask_mode)),
        "mask-type" => set!(mask_alpha = c.one_of(&[("luminance", false), ("alpha", true)])),
        "container-type" => set!(container_type = kw!(ContainerType, c)),
        "container-name" => set!(container_name = names(c).map(list)),
        "container" => {
            let name = list(names(c)?);
            let kind = if c.delim('/') { kw!(ContainerType, c)? } else { ContainerType::Normal };
            c.done().then_some(())?;
            let r = Rc::make_mut(&mut s.rare);
            (r.container_name, r.container_type) = (name, kind);
        }
        "mask" => {
            let v = mask(c)?;
            let r = Rc::make_mut(&mut s.rare);
            (r.mask_image, r.mask_position, r.mask_size, r.mask_repeat) = (list(v.images), list(v.positions), list(v.sizes), list(v.repeats));
            (r.mask_border, r.mask_border_luminance) = (None, false);
            (r.mask_origin, r.mask_clip, r.mask_composite, r.mask_mode) = (list(v.origins), list(v.clips), list(v.composites), list(v.modes));
        }
        "orphans" => set!(orphans = whole(c)),
        "widows" => set!(widows = whole(c)),
        "column-count" => set!(column_count = column_count(c)),
        "column-width" => set!(column_width = auto_or(c, positive_px)),
        "column-height" => set!(column_height = auto_or(c, positive_px)),
        "column-wrap" => set!(column_wrap = c.one_of(&[("auto", None), ("nowrap", Some(false)), ("wrap", Some(true))])),
        "columns" => {
            let (mut width, mut count, mut height) = (None, None, None);
            // Każde `auto` może dotyczyć szerokości albo liczby, więc niczego nie przesądza.
            for _ in 0..2 {
                if c.keyword("auto") {
                    continue;
                }
                match column_count(c) {
                    Some(n) if count.is_none() => count = n,
                    None if width.is_none() && !c.done() && !c.clone().delim('/') => width = Some(c.px().filter(|w| *w >= 0.0)?),
                    None => {}
                    _ => return None,
                }
            }
            if c.delim('/') {
                height = auto_or(c, |c| c.px().filter(|w| *w >= 0.0))?;
            }
            if !c.done() {
                return None;
            }
            let r = Rc::make_mut(&mut s.rare);
            (r.column_width, r.column_count, r.column_height) = (width, count, height);
        }
        "column-fill" => set!(column_fill_auto = c.one_of(&[("balance", false), ("balance-all", false), ("auto", true)])),
        "column-span" => set!(column_span_all = c.one_of(&[("none", false), ("all", true)])),
        "break-before" => set!(break_before = kw!(Break, c)),
        "break-after" => set!(break_after = kw!(Break, c)),
        "break-inside" => set!(break_inside = kw!(Break, c).filter(|b| matches!(b, Break::Auto | Break::Avoid | Break::AvoidPage | Break::AvoidColumn))),
        "box-decoration-break" => set!(decoration_clone = c.one_of(&[("slice", false), ("clone", true)])),
        "contain-intrinsic-width" => set!(contain_width = hint(c)),
        "contain-intrinsic-height" => set!(contain_height = hint(c)),
        "contain-intrinsic-size" => {
            let v = pair(c, hint)?;
            let r = Rc::make_mut(&mut s.rare);
            (r.contain_width, r.contain_height) = v;
        }
        "white-space-trim" => {
            let mut trim = 0;
            while !c.done() {
                let one = c.one_of(&[("none", 0), ("discard-before", 1), ("discard-after", 2), ("discard-inner", 4)])?;
                if one & trim != 0 || one == 0 && !(trim == 0 && c.done()) {
                    return None;
                }
                trim |= one;
            }
            set!(space_trim = Some(trim))
        }
        "text-box-trim" => set!(text_trim = kw!(TextTrim, c)),
        "text-box-edge" => set!(text_edge = text_edge(c)),
        "max-lines" => set!(max_lines = max_lines(c)),
        "initial-letter" => set!(initial_letter = initial_letter(c)),
        "continue" => set!(carry = kw!(Continue, c)),
        "block-ellipsis" => set!(block_ellipsis = block_ellipsis(c)),
        "box-flex" => set!(box_flex = c.number().filter(|n| *n >= 0.0)),
        "box-orient" => set!(box_vertical = c.one_of(&[("horizontal", false), ("inline-axis", false), ("vertical", true), ("block-axis", true)])),
        "content-visibility" => {
            const HOLD: Contain = Contain { any: true, layout: true, paint: true, style: true, ..Contain::NONE };
            set!(content_visibility = c.one_of(&[("visible", Contain::NONE), ("auto", HOLD), ("hidden", Contain { size: true, skip: true, ..HOLD })]))
        }
        _ => return gaps::set(&mut s.rare, name, c),
    }
    Some(())
}

/// Dodatnia liczba całkowita.
fn whole(c: &mut Cur) -> Option<u16> {
    c.integer().filter(|n| *n >= 1).map(|n| n.min(u16::MAX as i32) as u16)
}

fn auto_or<'a, T>(c: &mut Cur<'a>, f: impl FnOnce(&mut Cur<'a>) -> Option<T>) -> Option<Option<T>> {
    if c.keyword("auto") { Some(None) } else { f(c).map(Some) }
}

fn column_count(c: &mut Cur) -> Option<Option<u16>> {
    auto_or(c, |c| c.attempt(whole))
}

/// Nazwy rozdzielone odstępami albo `none`.
fn names(c: &mut Cur) -> Option<Vec<Box<str>>> {
    let mut out: Vec<Box<str>> = Vec::new();
    while let Some(n) = c.ident() {
        out.push(Box::from(&*n));
    }
    let none = out.iter().any(|n| n.eq_ignore_ascii_case("none"));
    (!out.is_empty() && (!none || out.len() == 1)).then(|| if none { Vec::new() } else { out })
}

/// Identyfikator z `url(#id)`. `None` w środku oznacza słowo `none`.
fn reference(c: &mut Cur) -> Option<Option<Rc<str>>> {
    if c.keyword("none") { Some(None) } else { c.url().map(|u| Some(u.trim_start_matches('#').into())) }
}

fn fill(c: &mut Cur) -> Option<Fill> {
    if c.keyword("none") {
        return Some(Fill::None);
    }
    if let Some(id) = reference(c) {
        let other = if c.keyword("none") { None } else { color::parse(c) };
        return Some(Fill::Url(id?, other));
    }
    // Kolor z elementu, który użył symbolu lub znacznika. Zwykle jest nim `currentColor`.
    if c.keyword("context-fill") || c.keyword("context-stroke") {
        return Some(Fill::Paint(Paint::Current));
    }
    color::parse(c).map(Fill::Paint)
}

/// Zna też dawne nazwy z `-webkit-mask-composite`.
fn composite(c: &mut Cur) -> Option<Composite> {
    kw!(Composite, c).or_else(|| {
        c.one_of(&[
            ("source-over", Composite::Add), ("source-in", Composite::Intersect), ("destination-in", Composite::Intersect),
            ("source-out", Composite::Subtract), ("xor", Composite::Exclude),
        ])
    })
}

#[derive(Default)]
struct Mask {
    images: Vec<Image>,
    positions: Vec<(Len, Len)>,
    sizes: Vec<BgSize>,
    repeats: Vec<(Repeat, Repeat)>,
    origins: Vec<RefBox>,
    clips: Vec<Option<RefBox>>,
    composites: Vec<Composite>,
    modes: Vec<Option<bool>>,
}

fn mask_mode(c: &mut Cur) -> Option<Option<bool>> {
    c.one_of(&[("alpha", Some(false)), ("luminance", Some(true)), ("match-source", None)])
}

/// Skrót `mask`. Składnia warstwy jest jak w `background`, ale bez koloru.
fn mask(c: &mut Cur) -> Option<Mask> {
    let mut m = Mask::default();
    for mut c in c.split_commas() {
        let c = &mut c;
        let (mut img, mut pos, mut size, mut rep, mut com, mut mode, mut boxes, mut open) = (Image::None, None, None, (Repeat::Repeat, Repeat::Repeat), Composite::Add, None, vec![], false);
        if c.done() {
            return None;
        }
        while !c.done() {
            if let Some(v) = image(c) {
                img = v;
            } else if let Some(v) = bg_repeat(c) {
                rep = v;
            } else if let Some(v) = composite(c) {
                com = v;
            } else if let Some(v) = kw!(RefBox, c).filter(|b| !matches!(b, RefBox::Margin | RefBox::Half)) {
                boxes.push(v);
            } else if !open && c.keyword("no-clip") {
                open = true;
            } else if let Some(v) = mask_mode(c) {
                mode = v;
            } else {
                pos = Some(position(c).filter(|_| pos.is_none())?);
                if c.delim('/') {
                    size = Some(bg_size(c)?);
                }
            }
        }
        // One box for the origin and one for the clip.
        if boxes.len() + open as usize > 2 {
            return None;
        }
        m.images.push(img);
        m.positions.push(pos.unwrap_or((Len::ZERO, Len::ZERO)));
        m.sizes.push(size.unwrap_or(BgSize::Size(Size::Auto, Size::Auto)));
        m.repeats.push(rep);
        m.origins.push(boxes.first().copied().unwrap_or(RefBox::Border));
        m.clips.push(if open { None } else { Some(boxes.last().copied().unwrap_or(RefBox::Border)) });
        m.modes.push(mode);
        m.composites.push(com);
    }
    // `mask: none` to brak maski, a nie maska, która zakrywa wszystko.
    if m.images.iter().all(|i| *i == Image::None) { Some(Mask::default()) } else { Some(m) }
}

/// Tekst pierwszego składnika wartości (token albo cała funkcja).
fn token_text<'a>(c: &mut Cur<'a>) -> Option<&'a str> {
    let before = c.rest();
    if c.function().is_none() {
        c.accept(Some)?;
    }
    Some(before[..before.len() - c.rest().len()].trim())
}

fn four<'a, T: Clone>(c: &mut Cur<'a>, f: impl Fn(&mut Cur<'a>) -> Option<T>) -> Option<[T; 4]> {
    let top = f(c)?;
    let right = f(c).unwrap_or_else(|| top.clone());
    let bottom = f(c).unwrap_or_else(|| top.clone());
    let left = f(c).unwrap_or_else(|| right.clone());
    Some([top, right, bottom, left])
}

fn pair<'a, T: Clone>(c: &mut Cur<'a>, f: impl Fn(&mut Cur<'a>) -> Option<T>) -> Option<(T, T)> {
    let a = f(c)?;
    let b = f(c).unwrap_or_else(|| a.clone());
    Some((a, b))
}

/// Lista rozdzielona przecinkami. Każda część musi być zużyta w całości.
fn commas<'a, T>(c: &mut Cur<'a>, f: impl Fn(&mut Cur<'a>) -> Option<T>) -> Option<List<T>> {
    c.split_commas().into_iter().map(|mut p| f(&mut p).filter(|_| p.done())).collect::<Option<Vec<_>>>().map(list)
}

/// Długość nieujemna. Liczba poniżej zera jest błędem, a ujemny wynik `calc()` staje się zerem.
fn positive(c: &mut Cur) -> Option<Len> {
    let plain = c.rest().trim_start().starts_with('-');
    c.attempt(|c| match c.len()? {
        Len::Linear { px, pct } if px < 0.0 && pct <= 0.0 || px <= 0.0 && pct < 0.0 => (!plain).then_some(Len::ZERO),
        l => Some(l),
    })
}

fn positive_px(c: &mut Cur) -> Option<f32> {
    c.attempt(|c| if let Len::Linear { px, pct: 0.0 } = positive(c)? { Some(px) } else { None })
}

fn size(c: &mut Cur) -> Option<Size> {
    if c.keyword("auto") { Some(Size::Auto) } else { c.len().map(Size::Len) }
}

/// `scroll-padding`: `auto` or a length that isn't negative.
fn clear(c: &mut Cur) -> Option<Size> {
    if c.keyword("auto") { Some(Size::Auto) } else { positive(c).map(Size::Len) }
}

fn positive_size(c: &mut Cur) -> Option<Size> {
    c.one_of(&[
        ("auto", Size::Auto),
        ("min-content", Size::MinContent),
        ("max-content", Size::MaxContent),
        ("fit-content", Size::FitContent),
        ("-webkit-fit-content", Size::FitContent),
        ("-moz-fit-content", Size::FitContent),
        ("stretch", Size::Stretch),
        ("-webkit-fill-available", Size::Stretch),
    ])
    .or_else(|| positive(c).map(Size::Len))
}

fn hint(c: &mut Cur) -> Option<Hint> {
    let auto = c.keyword("auto");
    if c.keyword("none") { Some(Hint { auto, size: None }) } else { c.px().filter(|v| *v >= 0.0).map(|v| Hint { auto, size: Some(v) }) }
}

fn max_size(c: &mut Cur) -> Option<Size> {
    if c.keyword("none") { Some(Size::Auto) } else { positive_size(c) }
}

fn flex_basis(c: &mut Cur) -> Option<Size> {
    if c.keyword("content") { Some(Size::Content) } else { positive_size(c) }
}

fn gap(c: &mut Cur) -> Option<Option<Len>> {
    if c.keyword("normal") { Some(None) } else { positive(c).map(Some) }
}

fn spacing(c: &mut Cur) -> Option<Len> {
    if c.keyword("normal") { Some(Len::ZERO) } else { c.len() }
}

/// Between ideographs and: letters, digits.
fn autospace(c: &mut Cur) -> Option<(bool, bool)> {
    if let Some(v) = c.one_of(&[("normal", (true, true)), ("auto", (true, true)), ("no-autospace", (false, false))]) {
        return Some(v);
    }
    let (mut letters, mut digits) = (false, false);
    while !c.done() {
        match c.ident()?.to_ascii_lowercase().as_str() {
            "ideograph-alpha" if !letters => letters = true,
            "ideograph-numeric" if !digits => digits = true,
            "insert" | "punctuation" => {}
            _ => return None,
        }
    }
    Some((letters, digits))
}

/// `text-transform`: one change of case and independent changes of letter shapes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TextTransform {
    pub case: Case,
    pub wide: bool,
    /// Small kana become full-size.
    pub kana: bool,
    pub math: bool,
}

impl TextTransform {
    pub const NONE: TextTransform = TextTransform { case: Case::Keep, wide: false, kana: false, math: false };

    fn parse(c: &mut Cur) -> Option<TextTransform> {
        let mut t = TextTransform::NONE;
        if c.keyword("none") {
            return Some(t);
        }
        if c.keyword("math-auto") {
            return Some(TextTransform { math: true, ..t });
        }
        while !c.done() {
            match c.one_of(&[("full-width", true), ("full-size-kana", false)]) {
                Some(true) if !t.wide => t.wide = true,
                Some(false) if !t.kana => t.kana = true,
                None if t.case == Case::Keep => t.case = kw!(Case, c).filter(|c| *c != Case::Keep)?,
                _ => return None,
            }
        }
        (t != TextTransform::NONE).then_some(t)
    }

    pub(crate) fn css(self) -> String {
        let mut words = vec![];
        if self.case != Case::Keep {
            words.extend(Case::TABLE.iter().find(|c| c.1 == self.case).map(|c| c.0));
        }
        words.extend([("full-width", self.wide), ("full-size-kana", self.kana), ("math-auto", self.math)].iter().filter(|w| w.1).map(|w| w.0));
        if words.is_empty() { "none".into() } else { words.join(" ") }
    }
}

pub(crate) fn line_width(c: &mut Cur) -> Option<f32> {
    let w = c.one_of(&[("thin", 1.0), ("medium", 3.0), ("thick", 5.0)]).map(|w| w * c.units.zoom).or_else(|| positive_px(c))?;
    Some(whole_line(w))
}

/// Thin lines do not disappear: Chrome rounds down, but not below a pixel.
fn whole_line(w: f32) -> f32 {
    if w > 0.0 && w < 1.0 { 1.0 } else { w.floor() }
}

/// Grubość, styl i kolor w dowolnej kolejności.
pub(crate) fn line(c: &mut Cur) -> Option<(f32, BorderStyle, Paint)> {
    let (mut w, mut st, mut col) = (None, None, None);
    while !c.done() {
        if w.is_none()
            && let Some(v) = line_width(c)
        {
            w = Some(v);
        } else if st.is_none()
            && let Some(v) = kw!(BorderStyle, c).or_else(|| c.keyword("auto").then_some(BorderStyle::Solid))
        {
            st = Some(v);
        } else if col.is_none() {
            col = Some(color::parse(c)?);
        } else {
            return None;
        }
    }
    Some((w.unwrap_or_else(|| whole_line(3.0 * c.units.zoom)), st.unwrap_or(BorderStyle::None), col.unwrap_or(Paint::Current)))
}

fn families(c: &mut Cur) -> Option<Vec<Box<str>>> {
    c.split_commas()
        .into_iter()
        .map(|mut p| {
            if let Some(s) = p.string() {
                return p.done().then(|| s.into());
            }
            let mut name = p.ident()?.into_owned();
            // Nazwy ogólne nie zależą od wielkości liter, a słowa wspólne dla całego CSS nie mogą być krojem.
            if p.done() {
                let low = name.to_ascii_lowercase();
                match &*low {
                    "inherit" | "initial" | "unset" | "revert" | "revert-layer" | "default" => return None,
                    "serif" | "sans-serif" | "monospace" | "cursive" | "fantasy" | "system-ui" | "math" => name = low,
                    _ => {}
                }
            }
            while !p.done() {
                name = format!("{name} {}", p.ident()?);
            }
            Some(name.into())
        })
        .collect::<Option<Vec<_>>>()
        .inspect(|_| *c = Cur::new("", c.units))
}

/// Rozmiar pisma i to, czy nie zależy od domyślnego rozmiaru przeglądarki.
fn font_size(c: &mut Cur, parent: &Style) -> Option<(f32, bool)> {
    let size = parent.font_size;
    if let Some(v) = c.one_of(&[
        ("xx-small", 9.0), ("x-small", 10.0), ("small", 13.0), ("medium", 16.0), ("large", 18.0), ("x-large", 24.0),
        ("xx-large", 32.0), ("xxx-large", 48.0),
    ]) {
        return Some((v * c.units.zoom, false));
    }
    if let Some(v) = c.one_of(&[("smaller", size / 1.2), ("larger", size * 1.2)]) {
        return Some((v, parent.absolute_size));
    }
    // Rozmiar względny to taki, który zmienia się razem z rozmiarem rodzica. `rem` Chromium uznaje za bezwzględny.
    let mut other = c.clone();
    other.units.em += 1.0;
    let v = positive(c)?.resolve(size);
    let relative = positive(&mut other).is_some_and(|l| l.resolve(size + 1.0) != v);
    Some((v, !relative || parent.absolute_size))
}

fn font_weight(c: &mut Cur, parent: u16) -> Option<u16> {
    let bolder = match parent { 0..350 => 400, 350..550 => 700, _ => 900.max(parent) };
    let lighter = match parent { 0..550 => 100, 550..750 => 400, _ => 700 };
    c.one_of(&[("normal", 400), ("bold", 700), ("bolder", bolder), ("lighter", lighter)])
        .or_else(|| c.attempt(|c| c.number().filter(|n| (1.0..=1000.0).contains(n)).map(|n| n as u16)))
}

fn font_style(c: &mut Cur) -> Option<bool> {
    let italic = c.one_of(&[("normal", false), ("italic", true), ("oblique", true)])?;
    // Pochylenia w lewo nie dorabiamy, więc ujemny kąt daje pismo proste.
    Some(italic && c.angle().is_none_or(|a| a > 0.0))
}

/// Czy wolno dorobić pogrubienie, pochylenie i kapitaliki.
fn synthesis(c: &mut Cur) -> Option<[bool; 3]> {
    let mut out = [false; 3];
    if c.keyword("none") {
        return Some(out);
    }
    while !c.done() {
        out[c.one_of(&[("weight", 0), ("style", 1), ("small-caps", 2)])?] = true;
    }
    (out != [false; 3]).then_some(out)
}

fn line_height(c: &mut Cur, em: f32) -> Option<LineHeight> {
    if c.keyword("normal") {
        return Some(LineHeight::Normal);
    }
    if let Some(n) = c.number() {
        return (n >= 0.0).then_some(LineHeight::Number(n));
    }
    c.units.em = em;
    positive(c).map(|l| LineHeight::Px(l.resolve(em)))
}

/// Rodzaj znacznika i styl numeracji, gdy sam rodzaj nie wystarcza.
fn list_type(c: &mut Cur) -> Option<(ListStyle, Option<Numbering>)> {
    if let Some(k) = kw!(ListStyle, c) {
        return Some((k, None));
    }
    let n = Numbering::parse(c)?;
    Some((if matches!(n, Numbering::Text(_)) { ListStyle::None } else { ListStyle::Decimal }, Some(n)))
}

fn shadows(c: &mut Cur) -> Option<List<Shadow>> {
    if c.keyword("none") {
        return Some(None);
    }
    commas(c, |c| {
        let (mut color, mut inset, mut lens) = (None, false, Vec::new());
        while !c.done() {
            if c.keyword("inset") {
                inset = true;
            } else if lens.is_empty() && let Some(x) = c.px() {
                lens.push(x);
                while let Some(v) = c.px() {
                    lens.push(v);
                }
            } else {
                color = Some(color::parse(c).filter(|_| color.is_none())?);
            }
        }
        if !(2..=4).contains(&lens.len()) || lens.get(2).is_some_and(|b| *b < 0.0) {
            return None;
        }
        let at = |i: usize| lens.get(i).copied().unwrap_or(0.0);
        Some(Shadow { x: at(0), y: at(1), blur: at(2), spread: at(3), color: color.unwrap_or(Paint::Current), inset })
    })
}

/// Pozycja tła: `center`, `left 10px top 20px`, `50% 0` i tak dalej.
pub(crate) fn position(c: &mut Cur) -> Option<(Len, Len)> {
    place(c, 4)
}

/// Pozycja z najwyżej `max` członów.
fn place(c: &mut Cur, max: usize) -> Option<(Len, Len)> {
    #[derive(Clone, Copy, PartialEq)]
    enum P { X(f32), Y(f32), Center }
    const WORDS: &[(&str, P)] =
        &[("left", P::X(0.0)), ("right", P::X(1.0)), ("top", P::Y(0.0)), ("bottom", P::Y(1.0)), ("center", P::Center)];
    let mut items: Vec<(Option<P>, Option<Len>)> = Vec::new();
    while items.len() < max {
        if let Some(w) = c.one_of(WORDS) {
            items.push((Some(w), None));
        } else if let Some(l) = c.len() {
            // Długość po słowie jest odsunięciem od tej krawędzi, o ile składnia jest cztero- lub trójczłonowa.
            items.push((None, Some(l)));
        } else {
            break;
        }
    }
    let mut merged: Vec<(Option<P>, Option<Len>)> = Vec::new();
    let offsets = items.len() > 2;
    for it in items {
        match merged.last_mut() {
            Some(prev) if offsets && it.0.is_none() && prev.0.is_some() && prev.1.is_none() => prev.1 = it.1,
            _ => merged.push(it),
        }
    }
    // Bez słów pierwszy człon jest poziomy, a drugi pionowy. Dwa człony nie mogą dotyczyć tej samej osi.
    let valid = match merged.as_slice() {
        [_] => true,
        [(a, _), (b, _)] => match (a, b) {
            (Some(P::X(_)), Some(P::X(_))) | (Some(P::Y(_)), Some(P::Y(_))) | (Some(P::Y(_)), None) | (None, Some(P::X(_))) => false,
            _ => !offsets || a.is_some() && b.is_some(),
        },
        _ => false,
    };
    if !valid {
        return None;
    }
    let edge = |frac: f32, off: Option<Len>| match off {
        None => Len::pct(frac),
        Some(Len::Linear { px, pct }) if frac == 1.0 => Len::Linear { px: -px, pct: 1.0 - pct },
        Some(l) => l,
    };
    let (mut x, mut y) = (None, None);
    if let [(Some(P::Y(_)), _), _] | [_, (Some(P::X(_)), _)] = merged.as_slice() {
        merged.reverse();
    }
    for (word, off) in merged {
        match word {
            Some(P::X(f)) => x = Some(edge(f, off)),
            Some(P::Y(f)) => y = Some(edge(f, off)),
            Some(P::Center) if x.is_none() => x = Some(Len::pct(0.5)),
            Some(P::Center) => y = Some(Len::pct(0.5)),
            None if x.is_none() => x = off,
            None => y = off,
        }
    }
    Some((x.unwrap_or(Len::pct(0.5)), y.unwrap_or(Len::pct(0.5))))
}

fn bg_size(c: &mut Cur) -> Option<BgSize> {
    c.one_of(&[("cover", BgSize::Cover), ("contain", BgSize::Contain)]).or_else(|| {
        let side = |c: &mut Cur| if c.keyword("auto") { Some(Size::Auto) } else { positive(c).map(Size::Len) };
        let w = side(c)?;
        Some(BgSize::Size(w, side(c).unwrap_or(Size::Auto)))
    })
}

fn bg_repeat(c: &mut Cur) -> Option<(Repeat, Repeat)> {
    if let Some(r) = c.one_of(&[("repeat-x", (Repeat::Repeat, Repeat::No)), ("repeat-y", (Repeat::No, Repeat::Repeat))]) {
        return Some(r);
    }
    pair(c, |c| kw!(Repeat, c))
}

fn background(s: &mut Style, c: &mut Cur) -> Option<()> {
    let (mut images, mut positions, mut sizes, mut repeats) = (vec![], vec![], vec![], vec![]);
    let (mut color, mut origins, mut clips, mut attached) = (Paint::Color(Color::TRANSPARENT), vec![], vec![], vec![]);
    let layers = c.split_commas();
    let last = layers.len() - 1;
    for (i, mut c) in layers.into_iter().enumerate() {
        let c = &mut c;
        let (mut img, mut pos, mut size, mut rep) = (Image::None, None, None, (Repeat::Repeat, Repeat::Repeat));
        let (mut boxes, mut still) = (vec![], Attach::Scroll);
        if c.done() {
            return None;
        }
        while !c.done() {
            if let Some(v) = image(c) {
                img = v;
            } else if let Some(v) = bg_repeat(c) {
                rep = v;
            } else if let Some(v) = clip_box(c) {
                boxes.push(v);
            } else if let Some(v) = kw!(Attach, c) {
                still = v;
            } else if pos.is_none()
                && let Some(v) = position(c)
            {
                pos = Some(v);
                if c.delim('/') {
                    size = Some(bg_size(c)?);
                }
            } else if i == last {
                color = color::parse(c)?;
            } else {
                return None;
            }
        }
        images.push(img);
        positions.push(pos.unwrap_or((Len::ZERO, Len::ZERO)));
        sizes.push(size.unwrap_or(BgSize::Size(Size::Auto, Size::Auto)));
        repeats.push(rep);
        attached.push(still);
        origins.push(boxes.first().map_or(BgBox::Padding, |b| if matches!(b, BgBox::Area | BgBox::AreaText) { BgBox::Border } else { *b }));
        clips.push(boxes.last().copied().unwrap_or(BgBox::Border));
    }
    s.bg_color = color;
    // Zwykłe `background: kolor` zostawia wspólny obiekt bez kopii.
    let any = images.iter().any(|i| *i != Image::None);
    let clips = if clips.iter().all(|c| *c == BgBox::Border) { None } else { list(clips) };
    // Kolor bez obrazu też może przewijać się z treścią.
    let attached = if attached.iter().any(|a| *a == Attach::Local || any && *a != Attach::Scroll) { list(attached) } else { None };
    // Settings of a layer without an image count too: a later rule may give only the image.
    fn kept<T: PartialEq>(any: bool, v: Vec<T>, initial: &T) -> List<T> {
        if any || v.iter().any(|x| x != initial) { list(v) } else { None }
    }
    let positions = kept(any, positions, &(Len::ZERO, Len::ZERO));
    let sizes = kept(any, sizes, &BgSize::Size(Size::Auto, Size::Auto));
    let repeats = kept(any, repeats, &(Repeat::Repeat, Repeat::Repeat));
    let origins = kept(any, origins, &BgBox::Padding);
    let r = &s.rare;
    if any || attached != r.bg_attach || clips != r.bg_clip || r.bg_image.is_some() || positions != r.bg_position || sizes != r.bg_size || repeats != r.bg_repeat || origins != r.bg_origin {
        let r = Rc::make_mut(&mut s.rare);
        r.bg_clip = clips;
        r.bg_image = if any { list(images) } else { None };
        (r.bg_position, r.bg_size, r.bg_repeat, r.bg_origin) = (positions, sizes, repeats, origins);
        r.bg_attach = attached;
    }
    Some(())
}

/// The shorthand `border-image` or `mask-border`, or one of its parts applied to the previous value.
fn border_image(old: Option<&BorderImage>, initial: BorderImage, part: &str, c: &mut Cur) -> Option<Option<BorderImage>> {
    let edge = |c: &mut Cur| {
        if c.keyword("auto") { Some(EdgeWidth::Auto) } else { c.number().map(EdgeWidth::Times).or_else(|| positive(c).map(EdgeWidth::Len)) }
    };
    let slice = |c: &mut Cur, v: &mut BorderImage| {
        v.fill = c.keyword("fill");
        // Liczba oznacza piksele obrazu.
        v.slice = four(c, |c| c.number().map(Len::px).or_else(|| positive(c)))?;
        v.fill |= c.keyword("fill");
        Some(())
    };
    let mut v = old.cloned().unwrap_or_else(|| initial.clone());
    match part {
        "-source" => v.source = image(c)?,
        "-slice" => slice(c, &mut v)?,
        "-width" => v.width = four(c, edge)?,
        "-outset" => v.outset = four(c, edge)?,
        "-repeat" => v.repeat = pair(c, |c| kw!(Spread, c))?,
        _ => {
            v = initial.clone();
            while !c.done() {
                if let Some(i) = image(c) {
                    v.source = i;
                } else if let Some(r) = c.attempt(|c| pair(c, |c| kw!(Spread, c))) {
                    v.repeat = r;
                } else {
                    slice(c, &mut v)?;
                    if c.delim('/') {
                        v.width = c.attempt(|c| four(c, edge)).unwrap_or(v.width);
                        if c.delim('/') {
                            v.outset = four(c, edge)?;
                        }
                    }
                }
            }
        }
    }
    c.done().then(|| (v != initial).then_some(v))
}

/// Lista funkcji `filter`. Sąsiednie zmiany kolorów łączą się w jedną macierz.
fn filters(c: &mut Cur) -> Option<List<Filter>> {
    if c.keyword("none") {
        return Some(None);
    }
    let mut out: Vec<Filter> = Vec::new();
    while !c.done() {
        if let Some(u) = c.url() {
            out.push(Filter::Url(u.into()));
            continue;
        }
        let (name, mut a) = c.function()?;
        let name = name.to_ascii_lowercase();
        let step = match name.as_str() {
            "blur" => Filter::Blur(if a.done() { 0.0 } else { a.px().filter(|v| *v >= 0.0)? }),
            "drop-shadow" => match &*shadows(&mut a)?? {
                [s] if !s.inset && s.spread == 0.0 => Filter::Shadow(s.clone()),
                _ => return None,
            },
            "hue-rotate" => Filter::Tint(Tint::HueRotate, if a.done() { 0.0 } else { a.angle_or_number()? }),
            _ => {
                let tint = Tint::TABLE.iter().find(|t| t.0 == name)?.1;
                let v = if a.done() { 1.0 } else { a.channel(1.0).filter(|v| *v >= 0.0)? };
                Filter::Tint(tint, if matches!(tint, Tint::Brightness | Tint::Contrast | Tint::Saturate) { v } else { v.min(1.0) })
            }
        };
        a.done().then_some(())?;
        out.push(step);
    }
    (!out.is_empty()).then(|| list(out))
}

/// Wagi, z jakimi filtry CSS liczą jasność.
const LUMA: [f32; 3] = [0.2126, 0.7152, 0.0722];

/// Miesza kolor z jego jasnością. `s = 0` daje szarość, a `s = 1` nic nie zmienia.
fn saturate(s: f32) -> [[f32; 5]; 4] {
    let mut m = [[0.0; 5]; 4];
    for (i, row) in m.iter_mut().take(3).enumerate() {
        for (j, v) in row.iter_mut().take(3).enumerate() {
            *v = LUMA[j] * (1.0 - s) + if i == j { s } else { 0.0 };
        }
    }
    m[3][3] = 1.0;
    m
}

impl Tint {
    /// Cztery wiersze macierzy kolorów: współczynniki czerwieni, zieleni, błękitu, alfy i wyraz wolny.
    pub fn matrix(self, v: f32) -> [[f32; 5]; 4] {
        // Ten sam przepis na każdy kanał: `a * kanał + b`.
        let same = |a: f32, b: f32| [[a, 0.0, 0.0, 0.0, b], [0.0, a, 0.0, 0.0, b], [0.0, 0.0, a, 0.0, b], [0.0, 0.0, 0.0, 1.0, 0.0]];
        match self {
            Tint::Brightness => same(v, 0.0),
            Tint::Contrast => same(v, 0.5 - 0.5 * v),
            Tint::Invert => same(1.0 - 2.0 * v, v),
            Tint::Opacity => {
                let mut m = same(1.0, 0.0);
                m[3][3] = v;
                m
            }
            Tint::Saturate => saturate(v),
            Tint::Grayscale => saturate(1.0 - v),
            Tint::HueRotate => hue_rotate(v),
            Tint::Sepia => {
                const SEPIA: [[f32; 3]; 3] = [[0.393, 0.769, 0.189], [0.349, 0.686, 0.168], [0.272, 0.534, 0.131]];
                let mut m = same(1.0, 0.0);
                for i in 0..3 {
                    for j in 0..3 {
                        m[i][j] = SEPIA[i][j] * v + if i == j { 1.0 - v } else { 0.0 };
                    }
                }
                m
            }
        }
    }
}

fn hue_rotate(deg: f32) -> [[f32; 5]; 4] {
    let (sin, cos) = deg.to_radians().sin_cos();
    const L: [f32; 3] = [0.213, 0.715, 0.072];
    const S: [[f32; 3]; 3] = [[-0.213, -0.715, 0.928], [0.143, 0.14, -0.283], [-0.787, 0.715, 0.072]];
    let mut m = [[0.0; 5]; 4];
    for i in 0..3 {
        for j in 0..3 {
            m[i][j] = L[j] + cos * (if i == j { 1.0 } else { 0.0 } - L[j]) + sin * S[i][j];
        }
    }
    m[3][3] = 1.0;
    m
}

fn clip_path(c: &mut Cur) -> Option<Option<Rc<ClipPath>>> {
    if let Some(r) = reference(c) {
        return Some(r.map(|id| Rc::new(ClipPath::Url(id))));
    }
    let area = |c: &mut Cur| kw!(RefBox, c);
    let before = area(c);
    let figure = c.attempt(figure);
    let area = before.or_else(|| area(c));
    (figure.is_some() || area.is_some()).then(|| Some(Rc::new(ClipPath::Shape(figure, area.unwrap_or(RefBox::Border)))))
}

fn offset_position(c: &mut Cur) -> Option<Option<Option<(Len, Len)>>> {
    if c.keyword("normal") {
        return Some(None);
    }
    if c.keyword("auto") { Some(Some(None)) } else { position(c).map(|p| Some(Some(p))) }
}

fn offset_rotate(c: &mut Cur) -> Option<Turn> {
    let word = |c: &mut Cur| c.one_of(&[("auto", 0.0), ("reverse", 180.0)]);
    let before = word(c);
    let angle = c.attempt(|c| c.angle());
    let base = before.or_else(|| word(c));
    (base.is_some() || angle.is_some()).then(|| Turn { auto: base.is_some(), angle: base.unwrap_or(0.0) + angle.unwrap_or(0.0) })
}

fn offset_path(c: &mut Cur) -> Option<Option<Rc<OffsetPath>>> {
    if c.keyword("none") {
        return Some(None);
    }
    let area = |c: &mut Cur| kw!(RefBox, c).filter(|b| !matches!(b, RefBox::Margin | RefBox::Half));
    let before = area(c);
    let text = c.rest();
    let ray = c.attempt(ray);
    let shape = if ray.is_some() { None } else { c.attempt(figure) };
    let text = &text[..text.len() - c.rest().len()];
    let after = before.or_else(|| area(c));
    let area = after.unwrap_or(RefBox::Border);
    let path = match (ray, shape) {
        (Some((angle, reach, contain, at)), _) => OffsetPath::Ray { angle, reach, contain, at, area },
        (None, None) if after.is_none() => return None,
        (None, figure) => {
            let placed = !matches!(figure, Some(Figure::Ellipse { .. })) || text.to_ascii_lowercase().contains("at ");
            OffsetPath::Figure { figure, placed, area }
        }
    };
    Some(Some(Rc::new(path)))
}

fn ray(c: &mut Cur) -> Option<(f32, Reach, bool, Option<(Len, Len)>)> {
    let (name, mut a) = c.function()?;
    let (mut angle, mut reach, mut contain, mut at) = (None, None, false, None);
    name.eq_ignore_ascii_case("ray").then_some(())?;
    while !a.done() {
        if angle.is_none() && let Some(v) = a.attempt(|c| c.angle()) {
            angle = Some(v);
        } else if reach.is_none() && let Some(v) = a.one_of(Reach::TABLE) {
            reach = Some(v);
        } else if !contain && a.keyword("contain") {
            contain = true;
        } else if at.is_none() && a.keyword("at") {
            at = Some(position(&mut a)?);
        } else {
            return None;
        }
    }
    Some((angle?, reach.unwrap_or(Reach::ClosestSide), contain, at))
}

fn shape_outside(c: &mut Cur) -> Option<Option<Rc<Outside>>> {
    if c.keyword("none") {
        return Some(None);
    }
    if let Some(i) = image(c) {
        return Some(Some(Rc::new(Outside::Image(i))));
    }
    let area = |c: &mut Cur| figure_box(c).map(Some).or_else(|| c.keyword("margin-box").then_some(None));
    let before = area(c);
    let figure = c.attempt(figure);
    let area = before.or_else(|| area(c));
    (figure.is_some() || area.is_some()).then(|| Some(Rc::new(Outside::Shape(figure, area.flatten()))))
}

fn figure(c: &mut Cur) -> Option<Figure> {
    let (name, mut a) = c.function()?;
    let a = &mut a;
    let round = |a: &mut Cur| {
        if !a.keyword("round") {
            return Some(std::array::from_fn(|_| (Len::ZERO, Len::ZERO)));
        }
        radii(a)
    };
    let center = |a: &mut Cur| if a.keyword("at") { position(a) } else { Some(CENTER) };
    let side = |a: &mut Cur| {
        if a.keyword("closest-side") {
            Some(Radius::Closest)
        } else if a.keyword("farthest-side") {
            Some(Radius::Farthest)
        } else {
            positive(a).map(Radius::Len)
        }
    };
    let rule = |a: &mut Cur| {
        let v = a.one_of(&[("nonzero", false), ("evenodd", true)]);
        if v.is_some() {
            a.comma();
        }
        v.unwrap_or(false)
    };
    let figure = match name.to_ascii_lowercase().as_str() {
        "inset" => Figure::Inset(four(a, |a| a.len())?, round(a)?),
        "rect" => {
            let mut side = |far: bool| if a.keyword("auto") { Some(Len::ZERO) } else { a.len().map(|l| if far { l.from_end() } else { l }) };
            let sides = [side(false)?, side(true)?, side(true)?, side(false)?];
            Figure::Inset(sides, round(a)?)
        }
        "xywh" => {
            let (x, y, w, h) = (a.len()?, a.len()?, positive(a)?, positive(a)?);
            let sides = [y.clone(), x.clone().add(w).from_end(), y.add(h).from_end(), x];
            Figure::Inset(sides, round(a)?)
        }
        "circle" => {
            let r = side(a).unwrap_or(Radius::Closest);
            Figure::Ellipse { circle: true, rx: r.clone(), ry: r, at: center(a)? }
        }
        "ellipse" => {
            let (rx, ry) = match side(a) {
                Some(x) => (x, side(a)?),
                None => (Radius::Closest, Radius::Closest),
            };
            Figure::Ellipse { circle: false, rx, ry, at: center(a)? }
        }
        "polygon" => {
            let even_odd = rule(a);
            let points = a.split_commas().into_iter().map(|mut p| Some((p.len()?, p.len()?)).filter(|_| p.done())).collect::<Option<Vec<_>>>()?;
            return Some(Figure::Polygon { even_odd, points: points.into() });
        }
        "path" => Figure::Path { css: false, even_odd: rule(a), steps: figure::path(&a.string()?)?.grown(a.units.zoom) },
        "shape" => {
            let even_odd = a.one_of(&[("nonzero", false), ("evenodd", true)]).unwrap_or(false);
            return Some(Figure::Path { css: true, even_odd, steps: figure::shape(a)? });
        }
        _ => return None,
    };
    a.done().then_some(figure)
}

/// Pudełko warstwy tła albo maski.
fn layer_box(c: &mut Cur) -> Option<BgBox> {
    c.attempt(|c| kw!(BgBox, c).filter(|b| !matches!(b, BgBox::Half | BgBox::Area)))
}

/// `background-clip` zna też samą ramkę, osobno albo razem z tekstem.
fn clip_box(c: &mut Cur) -> Option<BgBox> {
    if c.keyword("border-area") {
        return Some(if c.keyword("text") { BgBox::AreaText } else { BgBox::Area });
    }
    let own = layer_box(c)?;
    Some(if own == BgBox::Text && c.keyword("border-area") { BgBox::AreaText } else { own })
}

/// Pudełko, od którego liczy się figura.
fn figure_box(c: &mut Cur) -> Option<BgBox> {
    kw!(BgBox, c).filter(|b| !matches!(b, BgBox::Text | BgBox::Area))
}

/// Promienie rogów w składni `border-radius`.
fn radii(c: &mut Cur) -> Option<[(Len, Len); 4]> {
    let h = four(c, positive)?;
    let v = if c.delim('/') { four(c, positive)? } else { h.clone() };
    let mut v = v.into_iter();
    Some(h.map(|h| (h, v.next().unwrap())))
}

pub(crate) fn image(c: &mut Cur) -> Option<Image> {
    if c.keyword("none") {
        return Some(Image::None);
    }
    if let Some(u) = c.url() {
        return Some(Image::Url(u.into()));
    }
    c.attempt(|c| {
        let (name, mut a) = c.function()?;
        let name = name.to_ascii_lowercase();
        let name = name.strip_prefix("-webkit-").unwrap_or(&name);
        let plain = |color: Paint| {
            let stop = (Some(color), None);
            Image::Gradient(Rc::new(Gradient { kind: GradientKind::Linear(180.0), stops: vec![stop.clone(), stop], repeating: false }))
        };
        match name {
            "image-set" => return image_set(a),
            // Jednolity kolor zachowuje się jak gradient: nie ma własnych rozmiarów.
            "image" => return color::parse(&mut a).filter(|_| a.done()).map(plain),
            "light-dark" => {
                let mut two = a.split_commas().into_iter().map(|mut c| image(&mut c).filter(|_| c.done()));
                let (light, dark) = (two.next()??, two.next()??);
                let one = if a.units.dark { dark } else { light };
                // `none` jest tu przezroczystym obrazem, a nie jego brakiem.
                return two.next().is_none().then_some(if one == Image::None { plain(Paint::Color(Color::TRANSPARENT)) } else { one });
            }
            _ => {}
        }
        let (repeating, name) = name.strip_prefix("repeating-").map_or((false, name), |n| (true, n));
        gradient(name, repeating, &mut a).map(|g| Image::Gradient(Rc::new(g)))
    })
}

/// Wybiera z `image-set()` wariant dla zwykłego ekranu: najmniejszy wystarczająco gęsty.
fn image_set(mut a: Cur) -> Option<Image> {
    let mut found: Option<(f32, Image)> = None;
    for mut a in a.split_commas() {
        let img = if let Some(s) = a.string() { Image::Url(s.into()) } else { image(&mut a)? };
        let (mut density, mut known) = (1.0, true);
        while !a.done() {
            let below = a.rest().starts_with('-');
            if let Some(d) = a.resolution() {
                (!below).then_some(())?;
                density = d;
            } else {
                let (name, mut kind) = a.function()?;
                name.eq_ignore_ascii_case("type").then_some(())?;
                let kind = kind.string()?;
                known = crate::picture::TYPES.iter().any(|t| t.eq_ignore_ascii_case(&kind));
            }
        }
        let better = |old: f32| if old < 1.0 { density > old } else { (1.0..old).contains(&density) };
        if known && found.as_ref().is_none_or(|f| better(f.0)) {
            found = Some((density, img));
        }
    }
    // Obraz bez ani jednego punktu na piksel jest nieskończenie duży, więc nic z niego nie widać.
    Some(found.filter(|f| f.0 > 0.0).map_or(Image::None, |f| f.1))
}

fn gradient(name: &str, repeating: bool, a: &mut Cur) -> Option<Gradient> {
    let mut parts = a.split_commas();
    let head = &mut parts[0];
    // Przestrzeń mieszania może stać przed opisem kształtu albo po nim.
    let method = Method::parse(head);
    let center = || (Len::pct(0.5), Len::pct(0.5));
    // Początek opisuje kształt. Jeśli go nie ma, pierwsza część jest już kolorem.
    let (kind, explicit) = match name {
        "linear-gradient" => {
            if let Some(deg) = head.angle() {
                (GradientKind::Linear(deg), true)
            } else if head.keyword("to") {
                let (mut x, mut y) = (0.0, 0.0);
                while let Some(side) = head.one_of(&[("left", (-1.0, 0.0)), ("right", (1.0, 0.0)), ("top", (0.0, -1.0)), ("bottom", (0.0, 1.0))]) {
                    match side {
                        (0.0, v) => y = v,
                        (v, _) => x = v,
                    }
                }
                let kind = match (x, y) {
                    (0.0, 0.0) => return None,
                    (0.0, -1.0) => GradientKind::Linear(0.0),
                    (1.0, 0.0) => GradientKind::Linear(90.0),
                    (0.0, _) => GradientKind::Linear(180.0),
                    (_, 0.0) => GradientKind::Linear(270.0),
                    _ => GradientKind::Corner(x, y),
                };
                (kind, true)
            } else {
                (GradientKind::Linear(180.0), false)
            }
        }
        "radial-gradient" => {
            let (mut circle, mut size, mut at, mut any) = (None, None, center(), false);
            loop {
                if let Some(v) = head.one_of(&[("circle", true), ("ellipse", false)]) {
                    circle = Some(v);
                } else if let Some(v) = head.one_of(&[
                    ("closest-side", RadialSize::ClosestSide),
                    ("farthest-side", RadialSize::FarthestSide),
                    ("closest-corner", RadialSize::ClosestCorner),
                    ("farthest-corner", RadialSize::FarthestCorner),
                ]) {
                    size = Some(v);
                } else if head.keyword("at") {
                    at = position(head)?;
                } else if let Some(x) = positive(head) {
                    let y = positive(head);
                    circle = circle.or(Some(y.is_none()));
                    size = Some(RadialSize::Len(x.clone(), y.unwrap_or(x)));
                } else {
                    break;
                }
                any = true;
            }
            (GradientKind::Radial { circle: circle.unwrap_or(false), size: size.unwrap_or(RadialSize::FarthestCorner), at }, any)
        }
        "conic-gradient" => {
            let (mut from, mut at, mut any) = (0.0, center(), false);
            if head.keyword("from") {
                (from, any) = (head.angle()?, true);
            }
            if head.keyword("at") {
                (at, any) = (position(head)?, true);
            }
            (GradientKind::Conic { from, at }, any)
        }
        _ => return None,
    };
    let method = method.or_else(|| Method::parse(head));
    let explicit = explicit || method.is_some();
    if explicit && !head.done() {
        return None;
    }
    let conic = matches!(kind, GradientKind::Conic { .. });
    let stop = |c: &mut Cur| if conic { c.angle().map(|a| Len::pct(a / 360.0)).or_else(|| c.len()) } else { c.len() };
    let mut raw: Vec<(Option<(Raw, Paint)>, Option<Len>)> = Vec::new();
    for mut p in parts.into_iter().skip(explicit as usize) {
        let first = stop(&mut p);
        if first.is_some() && p.done() {
            // Podpowiedź musi stać między dwoma kolorami.
            raw.last().filter(|s| s.0.is_some())?;
            raw.push((None, first));
            continue;
        }
        // `currentColor` zostaje słowem, bo potomek może odziedziczyć tło, a mieć inny kolor tekstu.
        let col = if p.keyword("currentcolor") { (p.units.current.into(), Paint::Current) } else { color::raw(&mut p).map(|r| (r, Paint::Color(r.color())))? };
        let at = first.or_else(|| stop(&mut p));
        raw.push((Some(col), at));
        if let Some(second) = stop(&mut p) {
            raw.push((Some(col), Some(second)));
        }
        if !p.done() {
            return None;
        }
    }
    raw.last()?.0?;
    let modern = || raw.iter().filter_map(|s| s.0).any(|(r, _)| !r.legacy);
    let method = method.unwrap_or_else(|| if modern() { Method::OKLAB } else { Method::SRGB });
    let mut stops = Vec::new();
    for (i, (col, at)) in raw.iter().enumerate() {
        // Mieszanie poza sRGB przybliżają kolory pośrednie. Bez położenia rozkładają się równo między sąsiadami.
        if let (Some((b, _)), Some(&(Some((a, _)), _))) = (col, i.checked_sub(1).map(|i| &raw[i]))
            && method.space != Space::Srgb
        {
            let n = method.steps(a, *b);
            stops.extend((1..n).map(|k| (Some(Paint::Color(method.mix(a, *b, k as f32 / n as f32).color())), None)));
        }
        stops.push((col.map(|c| c.1), at.clone()));
    }
    Some(Gradient { kind, stops, repeating })
}

fn emphasis(c: &mut Cur) -> Option<Emphasis> {
    if c.keyword("none") {
        return Some(Emphasis::None);
    }
    if let Some(t) = c.string() {
        return Some(Emphasis::Text((&*t).into()));
    }
    let fill = |c: &mut Cur| c.one_of(&[("filled", false), ("open", true)]);
    let first = fill(c);
    let shape = c.one_of(EmphasisShape::TABLE);
    let open = first.or_else(|| fill(c));
    (open.is_some() || shape.is_some()).then(|| Emphasis::Shape { open: open.unwrap_or(false), shape })
}

fn decoration_line(c: &mut Cur) -> Option<u8> {
    use decoration::*;
    let table = &[("none", 0), ("underline", UNDERLINE), ("overline", OVERLINE), ("line-through", LINE_THROUGH), ("blink", 0)];
    let mut v = c.one_of(table)?;
    while let Some(more) = c.one_of(table) {
        v |= more;
    }
    Some(v)
}

fn thickness(c: &mut Cur) -> Option<Thickness> {
    if let Some(v) = c.one_of(&[("auto", Thickness::Auto), ("from-font", Thickness::Font)]) {
        return Some(v);
    }
    let em = c.units.em;
    c.len().map(|l| Thickness::Px(l.resolve(em)))
}

impl Style {
    /// Styl pierwszego wiersza bloku. Z `lead`, czyli stylu `::first-line`, bierze to, co się dziedziczy.
    pub fn led(&self, lead: &Style) -> Style {
        Style { rare: Rc::new(self.rare.inheriting(&lead.rare)), ..self.inheriting(lead) }
    }

    /// Dokłada tło, linie i położenie, które `::first-line` maluje jak element śródliniowy.
    pub fn dress(&mut self, lead: &Style) {
        if lead.bg_color != Style::default().bg_color || lead.rare.bg_image.is_some() {
            self.bg_color = lead.bg_color;
            let (to, from) = (Rc::make_mut(&mut self.rare), &lead.rare);
            to.bg_image = from.bg_image.clone();
            (to.bg_position, to.bg_size, to.bg_repeat, to.bg_clip, to.bg_origin) = (from.bg_position.clone(), from.bg_size.clone(), from.bg_repeat.clone(), from.bg_clip.clone(), from.bg_origin.clone());
        }
        if lead.decoration_line != 0 {
            (self.decoration_line, self.decoration_color, self.decoration_style, self.decoration_thickness) = (lead.decoration_line, lead.decoration_color, lead.decoration_style, lead.decoration_thickness);
        }
        self.vertical_align = lead.vertical_align.clone();
    }
}

impl Align {
    /// Wyrównanie bez słowa `safe` i to, czy ono było.
    pub fn unguarded(self) -> (Align, bool) {
        match self {
            Align::SafeCenter => (Align::Center, true),
            Align::SafeEnd => (Align::End, true),
            Align::UnsafeCenter => (Align::Center, false),
            Align::UnsafeEnd => (Align::End, false),
            Align::SafeFlexStart => (Align::FlexStart, true),
            Align::SafeFlexEnd => (Align::FlexEnd, true),
            a => (a, false),
        }
    }
}

/// Wyrównanie w poprzek wierszy. Nie zna `left` i `right`.
fn upright(c: &mut Cur) -> Option<Align> {
    align(c).filter(|a| !matches!(a, Align::Left | Align::Right))
}

fn both_aligns(c: &mut Cur) -> Option<(Align, Align)> {
    let first = upright(c)?;
    Some((first, align(c).unwrap_or(first)))
}

fn align(c: &mut Cur) -> Option<Align> {
    if c.keyword("safe") {
        // Element, który się nie mieści, wystaje za koniec, a nie przed początek.
        return Some(match kw!(Align, c)? {
            Align::Center => Align::SafeCenter,
            Align::FlexStart => Align::SafeFlexStart,
            Align::FlexEnd => Align::SafeFlexEnd,
            Align::End | Align::SelfEnd | Align::Right => Align::SafeEnd,
            a => a,
        });
    }
    let _ = c.keyword("unsafe") || c.keyword("legacy");
    if let Some(line) = c.one_of(&[("first", Align::Baseline), ("last", Align::LastBaseline)]) {
        return c.keyword("baseline").then_some(line);
    }
    kw!(Align, c)
}

fn track(c: &mut Cur) -> Option<Track> {
    if let Some(fr) = c.accept(|t| match t {
        Token::Dim(n, u) if u.eq_ignore_ascii_case("fr") => Some(n),
        _ => None,
    }) {
        return Some(Track::Fr(fr));
    }
    if let Some(s) = positive_size(c) {
        return Some(Track::Size(s));
    }
    c.attempt(|c| {
        let (name, mut a) = c.function()?;
        match name.to_ascii_lowercase().as_str() {
            "minmax" => {
                let mut p = a.split_commas();
                let max = track(p.get_mut(1)?)?;
                Some(Track::MinMax(positive_size(&mut p[0])?, Box::new(max)))
            }
            "fit-content" => positive(&mut a).map(Track::FitContent),
            _ => None,
        }
    })
}

fn tracks(c: &mut Cur) -> Option<Tracks> {
    if c.keyword("none") {
        return Some(Tracks::default());
    }
    let subgrid = c.keyword("subgrid");
    pieces(c, subgrid).map(|parts| Tracks { parts, subgrid })
}

fn line_names(c: &mut Cur) -> Option<Part> {
    let mut b = c.brackets()?;
    let names = std::iter::from_fn(|| b.ident()).map(|n| Rc::from(&*n)).collect();
    b.done().then_some(Part::Names(names))
}

fn pieces(c: &mut Cur, subgrid: bool) -> Option<Vec<Part>> {
    let mut out = Vec::new();
    while !c.done() {
        if let Some(names) = c.attempt(line_names) {
            out.push(names);
            continue;
        }
        let repeat = c.attempt(|c| {
            let (name, a) = c.function()?;
            name.eq_ignore_ascii_case("repeat").then_some(a)
        });
        let Some(mut a) = repeat else {
            if subgrid {
                return None;
            }
            out.push(Part::Track(track(c)?));
            continue;
        };
        let auto = a.one_of(&[("auto-fill", false), ("auto-fit", true)]);
        let count = if auto.is_some() { 1 } else { a.integer().filter(|n| *n > 0)?.min(1000) };
        a.comma().then_some(())?;
        let inner = pieces(&mut a, subgrid)?;
        if inner.is_empty() || inner.iter().any(is_auto) {
            return None;
        }
        match auto {
            Some(fit) => out.push(Part::Auto(fit, inner)),
            None => (0..count).for_each(|_| out.extend_from_slice(&inner)),
        }
    }
    // Obok automatycznego powtórzenia mogą stać tylko ścieżki o znanym rozmiarze.
    let known = |s: &Size| matches!(s, Size::Len(_));
    let fixed = |p: &Part| match p {
        Part::Track(Track::Size(s)) => known(s),
        Part::Track(Track::MinMax(a, b)) => known(a) || matches!(&**b, Track::Size(b) if known(b)),
        Part::Track(_) => false,
        _ => true,
    };
    let autos = out.iter().filter(|p| is_auto(p)).count();
    (autos == 0 || autos == 1 && out.iter().all(fixed)).then_some(out)
}

fn is_auto(p: &Part) -> bool {
    matches!(p, Part::Auto(..))
}

/// Same rozmiary ścieżek, bez nazw i powtórzeń.
fn sizes(c: &mut Cur) -> Option<List<Track>> {
    let mut out = Vec::new();
    while !c.done() {
        out.push(track(c)?);
    }
    (!out.is_empty()).then(|| list(out))
}

fn area_row(s: &str) -> Vec<Box<str>> {
    let mut row: Vec<String> = Vec::new();
    let mut last = ' ';
    for ch in s.chars() {
        // Dowolnie wiele kropek obok siebie to jedno puste pole.
        let fresh = if ch == '.' { last != '.' } else { last == '.' || last.is_whitespace() };
        if !ch.is_whitespace() {
            match row.last_mut().filter(|_| !fresh) {
                Some(name) if ch != '.' => name.push(ch),
                Some(_) => {}
                None => row.push(ch.into()),
            }
        }
        last = ch;
    }
    row.into_iter().map(Into::into).collect()
}

/// Wiersze muszą mieć tyle samo pól, a każdy obszar musi być prostokątem.
fn areas(rows: Vec<Vec<Box<str>>>) -> Option<List<Vec<Box<str>>>> {
    let width = rows.first()?.len();
    if width == 0 || rows.iter().any(|r| r.len() != width) {
        return None;
    }
    let cells = || rows.iter().enumerate().flat_map(|(y, r)| r.iter().enumerate().map(move |(x, n)| (x, y, n)));
    for (x, y, name) in cells().filter(|c| **c.2 != *".") {
        let first = cells().find(|c| c.2 == name)?;
        if (first.0, first.1) != (x, y) {
            continue;
        }
        let (mut x1, mut y1, mut count) = (x, y, 0);
        for c in cells().filter(|c| c.2 == name) {
            (x1, y1, count) = (x1.max(c.0), y1.max(c.1), count + 1);
        }
        if (x1 + 1 - x) * (y1 + 1 - y) != count || cells().any(|c| c.2 == name && c.0 < x) {
            return None;
        }
    }
    Some(list(rows))
}

/// What stands before and after the only `/`, if there is one.
fn halves<'a>(c: &Cur<'a>) -> Option<(&'a str, Option<&'a str>)> {
    let all = c.clone().split_by(Token::Delim('/'));
    (all.len() < 3).then(|| (all[0].rest(), all.get(1).map(Cur::rest)))
}

fn grid_template(s: &mut Style, c: &mut Cur) -> Option<()> {
    if c.keyword("none") {
        (s.grid_rows, s.grid_columns, s.grid_areas) = (Rc::default(), Rc::default(), None);
        return c.done().then_some(());
    }
    let (rows, columns) = halves(c)?;
    let mut r = Cur::new(rows, c.units);
    let (mut cells, mut row_tracks) = (Vec::new(), Tracks::default());
    if rows.contains(['"', '\'']) {
        while !r.done() {
            if let Some(names) = r.attempt(line_names) {
                row_tracks.parts.push(names);
                continue;
            }
            cells.push(area_row(&r.string()?));
            row_tracks.parts.push(Part::Track(track(&mut r).unwrap_or(Track::Size(Size::Auto))));
        }
    } else {
        row_tracks = tracks(&mut r)?;
    }
    let column_tracks = columns.map_or(Some(Tracks::default()), |t| tracks(&mut Cur::new(t, c.units)))?;
    let cells = if cells.is_empty() { None } else { areas(cells)? };
    (s.grid_rows, s.grid_columns, s.grid_areas) = (Rc::new(row_tracks), Rc::new(column_tracks), cells);
    Some(())
}

/// `grid`: szablon albo `auto-flow` po jednej ze stron ukośnika.
fn grid(s: &mut Style, c: &mut Cur) -> Option<()> {
    let units = c.units;
    let flow = |src: &str| {
        let mut c = Cur::new(src, units);
        let (mut flow, mut dense) = (false, false);
        while let Some(auto) = c.one_of(&[("auto-flow", true), ("dense", false)]) {
            (flow, dense) = (flow | auto, dense | !auto);
        }
        flow.then(|| if c.done() { Some((dense, None)) } else { sizes(&mut c).map(|t| (dense, t)) })
    };
    if let (rows, Some(columns)) = halves(c)? {
        let of = |src: &str| tracks(&mut Cur::new(src, units)).map(Rc::new);
        if let Some(auto) = flow(rows) {
            let ((dense, auto), columns) = (auto?, of(columns)?);
            (s.grid_rows, s.grid_columns, s.grid_areas) = (Rc::default(), columns, None);
            (s.grid_flow, s.grid_auto_rows, s.grid_auto_columns) = ((false, dense), auto, None);
            return Some(());
        }
        if let Some(auto) = flow(columns) {
            let ((dense, auto), rows) = (auto?, of(rows)?);
            (s.grid_rows, s.grid_columns, s.grid_areas) = (rows, Rc::default(), None);
            (s.grid_flow, s.grid_auto_columns, s.grid_auto_rows) = ((true, dense), auto, None);
            return Some(());
        }
    }
    grid_template(s, c)?;
    (s.grid_flow, s.grid_auto_rows, s.grid_auto_columns) = ((false, false), None, None);
    Some(())
}

fn lanes(c: &mut Cur) -> Lanes {
    let mut l = Lanes::default();
    loop {
        match c.one_of(&[("column", 0), ("row", 1), ("fill-reverse", 2), ("track-reverse", 3)]) {
            Some(2) => l.fill_reverse = true,
            Some(3) => l.track_reverse = true,
            Some(rows) => l.rows = Some(rows == 1),
            None => return l,
        }
    }
}

/// `grid-lanes`: ścieżki, obszary i kierunek w dowolnej kolejności.
fn grid_lanes(s: &mut Style, c: &mut Cur) -> Option<()> {
    let (mut dir, mut cells, mut list) = (Lanes::default(), None, Vec::new());
    let _ = c.keyword("none") || c.keyword("normal");
    while !c.done() {
        let more = lanes(c);
        dir = Lanes { rows: more.rows.or(dir.rows), fill_reverse: dir.fill_reverse | more.fill_reverse, track_reverse: dir.track_reverse | more.track_reverse };
        if more != Lanes::default() {
            continue;
        }
        if let Some(row) = c.string() {
            cells = Some(area_row(&row));
            continue;
        }
        // Lista ścieżek kończy się na pierwszym słowie kierunku albo napisie.
        let rest = c.rest();
        let end = ["row", "column", "fill-reverse", "track-reverse", "\"", "'"].iter().filter_map(|w| rest.find(&format!(" {w}"))).min().unwrap_or(rest.len());
        list.extend(pieces(&mut Cur::new(&rest[..end], c.units), false)?);
        *c = Cur::new(&rest[end..], c.units);
    }
    let tracks = Rc::new(Tracks { parts: list, subgrid: false });
    let rows = dir.rows == Some(true);
    s.grid_areas = match cells {
        Some(row) => areas(if rows { row.into_iter().map(|n| vec![n]).collect() } else { vec![row] })?,
        None => None,
    };
    (s.grid_rows, s.grid_columns) = if rows { (tracks, Rc::default()) } else { (Rc::default(), tracks) };
    (s.grid_auto_rows, s.grid_auto_columns, s.grid_lanes) = (None, None, dir);
    Some(())
}

/// Linie nad i pod tekstem. Jedno słowo obowiązuje z obu stron, a gdzie nie ma sensu, zastępuje je `text`.
fn text_edge(c: &mut Cur) -> Option<Option<(TextEdge, TextEdge)>> {
    if c.keyword("auto") {
        return Some(None);
    }
    let first = kw!(TextEdge, c)?;
    let second = c.attempt(|c| kw!(TextEdge, c));
    Some(Some(match (first, second) {
        (TextEdge::Alphabetic, None) => (TextEdge::Text, first),
        (TextEdge::Cap | TextEdge::Ex, None) => (first, TextEdge::Text),
        (_, None) => (first, first),
        (TextEdge::Alphabetic, _) | (_, Some(TextEdge::Cap | TextEdge::Ex)) => return None,
        (_, Some(s)) => (first, s),
    }))
}

/// How many lines an initial letter sinks.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Sink {
    Auto,
    Drop,
    Raise,
    Lines(u32),
}

fn initial_letter(c: &mut Cur) -> Option<(f32, Sink)> {
    if c.keyword("normal") {
        return Some((0.0, Sink::Auto));
    }
    let word = |c: &mut Cur| c.one_of(&[("drop", Sink::Drop), ("raise", Sink::Raise)]);
    let first = word(c);
    let size = c.number().filter(|n| *n >= 1.0)?;
    let sink = first.or_else(|| word(c)).or_else(|| c.attempt(|c| c.integer().filter(|n| *n > 0)).map(|n| Sink::Lines(n as u32)));
    Some((size, sink.unwrap_or(Sink::Auto)))
}

fn max_lines(c: &mut Cur) -> Option<(u32, bool)> {
    let mut auto = c.keyword("auto");
    let lines = c.attempt(|c| c.integer().filter(|n| *n > 0));
    auto |= lines.is_some() && !auto && c.keyword("auto");
    (auto || lines.is_some()).then_some((lines.unwrap_or(0) as u32, auto))
}

/// Pusty napis znaczy to samo, co brak wielokropka.
fn block_ellipsis(c: &mut Cur) -> Option<Option<Rc<str>>> {
    if let Some(word) = c.one_of(&[("no-ellipsis", None), ("ellipsis", Some("…"))]) {
        return Some(word.map(Rc::from));
    }
    one_line(c).map(|t| (!t.is_empty()).then(|| t.into()))
}

/// Napis, w którym każdy ciąg końców wiersza staje się jednym odstępem.
fn one_line(c: &mut Cur) -> Option<String> {
    let (mut out, mut broken) = (String::new(), false);
    for ch in c.string()?.chars() {
        let ends = matches!(ch, '\n'..='\r' | '\u{85}' | '\u{2028}' | '\u{2029}');
        if !(ends && broken) {
            out.push(if ends { ' ' } else { ch });
        }
        broken = ends;
    }
    Some(out)
}

/// Punkt listy, który nie jest zwykłym blokiem: `inline list-item`, `flow-root list-item` i oba naraz.
fn item_display(c: &mut Cur) -> Option<Display> {
    let (mut item, mut inline, mut root, mut words) = (false, false, false, 0);
    while !c.done() {
        match c.one_of(&[("list-item", 0), ("inline", 1), ("flow-root", 2), ("block", 3), ("flow", 3)])? {
            0 => item = true,
            1 => inline = true,
            2 => root = true,
            _ => {}
        }
        words += 1;
    }
    (item && (2..4).contains(&words) && (inline || root)).then_some(match (inline, root) {
        (true, true) => Display::InlineBlock,
        (true, false) => Display::Inline,
        _ => Display::FlowRoot,
    })
}

/// `inline grid`, `block flow-root` i podobne zapisy z dwóch słów.
fn two_word_display(c: &mut Cur) -> Option<Display> {
    let (mut inline, mut inner, mut item, mut words) = (false, None, false, 0);
    while !c.done() {
        words += 1;
        match c.one_of(&[("block", 0), ("inline", 1), ("list-item", 2)]) {
            Some(1) => inline = true,
            Some(2) => item = true,
            Some(_) => {}
            None => {
                let table = [("flow", Display::Block), ("flow-root", Display::FlowRoot), ("table", Display::Table), ("flex", Display::Flex), ("grid", Display::Grid), ("grid-lanes", Display::GridLanes)];
                inner = Some(c.one_of(&table).filter(|_| inner.is_none())?);
            }
        }
    }
    if words < 2 {
        // Samo `flow` to zwykły blok.
        return inner.filter(|&d| d == Display::Block);
    }
    Some(match (inner.unwrap_or(Display::Block), inline) {
        _ if item => return inner.is_none_or(|d| d == Display::Block).then_some(Display::ListItem),
        (Display::Block, true) => Display::Inline,
        (Display::FlowRoot, true) => Display::InlineBlock,
        (Display::Table, true) => Display::InlineTable,
        (Display::Flex, true) => Display::InlineFlex,
        (Display::Grid, true) => Display::InlineGrid,
        (Display::GridLanes, true) => Display::InlineGridLanes,
        (d, _) => d,
    })
}

fn grid_line(c: &mut Cur) -> Option<GridLine> {
    if c.keyword("auto") {
        return Some(GridLine::Auto);
    }
    let (mut span, mut number, mut name) = (false, None, None);
    loop {
        if !span && c.keyword("span") {
            span = true;
        } else if let Some(n) = number.is_none().then(|| c.integer()).flatten() {
            number = Some(n);
        } else if let Some(n) = name.is_none().then(|| c.ident()).flatten() {
            name = Some(Rc::from(&*n));
        } else {
            break;
        }
    }
    match (span, number, name) {
        (_, Some(0), _) => None,
        (true, None, None) => None,
        (true, n, name) => Some(GridLine::Span(u32::try_from(n.unwrap_or(1)).ok()?, name)),
        (false, n, Some(name)) => Some(GridLine::Named(name, n)),
        (false, n, None) => n.map(GridLine::Line),
    }
}

fn grid_lines(c: &mut Cur, max: usize) -> Option<Vec<GridLine>> {
    let mut v = vec![grid_line(c)?];
    while v.len() < max && c.delim('/') {
        v.push(grid_line(c)?);
    }
    c.done().then_some(v)
}

/// Pominięty koniec powtarza nazwę początku, a w innych przypadkach jest automatyczny.
fn named_or_auto(l: &GridLine) -> GridLine {
    if let GridLine::Named(_, None) = l { l.clone() } else { GridLine::Auto }
}

fn pair_of(l: &[GridLine]) -> (GridLine, GridLine) {
    (l[0].clone(), l.get(1).cloned().unwrap_or_else(|| named_or_auto(&l[0])))
}

pub(crate) fn transforms(c: &mut Cur) -> Option<List<Transform>> {
    if c.keyword("none") {
        return Some(None);
    }
    let mut out = Vec::new();
    while !c.done() {
        let (name, mut a) = c.function()?;
        let mut p = a.split_commas();
        let one = |c: Option<&mut Cur>| c.and_then(|c| c.channel(1.0));
        let zero = || Some(Len::ZERO);
        out.push(match name.to_ascii_lowercase().as_str() {
            "translate" => Transform::Translate(p[0].len()?, p.get_mut(1).map_or_else(zero, |c| c.len())?, 0.0),
            "translate3d" => Transform::Translate(p[0].len()?, p.get_mut(1)?.len()?, p.get_mut(2)?.px()?),
            "translatex" => Transform::Translate(p[0].len()?, Len::ZERO, 0.0),
            "translatey" => Transform::Translate(Len::ZERO, p[0].len()?, 0.0),
            "translatez" => Transform::Translate(Len::ZERO, Len::ZERO, p[0].px()?),
            "scale" => {
                let x = one(p.first_mut())?;
                Transform::Scale([x, one(p.get_mut(1)).unwrap_or(x), 1.0])
            }
            "scale3d" => Transform::Scale([one(p.first_mut())?, one(p.get_mut(1))?, one(p.get_mut(2))?]),
            "scalex" => Transform::Scale([one(p.first_mut())?, 1.0, 1.0]),
            "scaley" => Transform::Scale([1.0, one(p.first_mut())?, 1.0]),
            "scalez" => Transform::Scale([1.0, 1.0, one(p.first_mut())?]),
            "rotate" | "rotatez" => Transform::Rotate([0.0, 0.0, 1.0], p[0].angle()?),
            "rotatex" => Transform::Rotate([1.0, 0.0, 0.0], p[0].angle()?),
            "rotatey" => Transform::Rotate([0.0, 1.0, 0.0], p[0].angle()?),
            "rotate3d" => {
                let axis = [p[0].number()?, p.get_mut(1)?.number()?, p.get_mut(2)?.number()?];
                Transform::Rotate(axis, p.get_mut(3)?.angle()?)
            }
            "skew" => Transform::Skew([Some(p[0].angle()?), Some(p.get_mut(1).map_or(Some(0.0), |c| c.angle())?)]),
            "skewx" => Transform::Skew([Some(p[0].angle()?), None]),
            "skewy" => Transform::Skew([None, Some(p[0].angle()?)]),
            "perspective" => Transform::Perspective(if p[0].keyword("none") { None } else { Some(p[0].px().filter(|d| *d >= 0.0)?) }),
            "matrix" | "matrix3d" => {
                let v = p.iter_mut().map(|c| c.number()).collect::<Option<Vec<_>>>()?;
                if name.len() == 6 { Transform::Matrix(v.try_into().ok()?) } else { Transform::Space(Rc::new(v.try_into().ok()?)) }
            }
            _ => return None,
        });
    }
    Some(list(out))
}

fn quotes(c: &mut Cur) -> Option<Option<Rc<[(Rc<str>, Rc<str>)]>>> {
    if c.keyword("auto") {
        return Some(None);
    }
    let mut out = Vec::new();
    if !c.keyword("none") {
        while !c.done() {
            out.push((c.string()?.into(), c.string()?.into()));
        }
    }
    Some(Some(out.into()))
}

fn clip_rect(c: &mut Cur) -> Option<[Option<f32>; 4]> {
    let (name, mut a) = c.function()?;
    let mut out = [None; 4];
    let mut commas = 0;
    for (i, side) in out.iter_mut().enumerate() {
        if i > 0 {
            commas += a.comma() as i32;
        }
        *side = if a.keyword("auto") { None } else { Some(a.px()?) };
    }
    // Starsza składnia nie ma przecinków, ale mieszać ich nie wolno.
    (name.eq_ignore_ascii_case("rect") && a.done() && matches!(commas, 0 | 3)).then_some(out)
}

/// Pary „nazwa liczba”. Brak liczby oznacza `default`.
fn counters(c: &mut Cur, default: i32) -> Option<List<(Rc<str>, i32)>> {
    if c.keyword("none") {
        return Some(None);
    }
    let mut out = Vec::new();
    while !c.done() {
        out.push((c.ident()?.into(), c.integer().unwrap_or(default)));
    }
    (!out.is_empty()).then(|| list(out))
}

fn content(c: &mut Cur) -> Option<List<Content>> {
    if c.keyword("normal") {
        return Some(None);
    }
    if c.keyword("none") {
        return Some(Some([Content::None].into()));
    }
    let mut out = Vec::new();
    while !c.done() {
        if c.delim('/') {
            // Po ukośniku jest tekst alternatywny.
            while c.accept(Some).is_some() {}
            break;
        }
        out.push(if let Some(s) = c.string() {
            Content::Text(s.into())
        } else if let Some(u) = c.attempt(|c| if let Image::Url(u) = image(c)? { Some(u) } else { None }) {
            Content::Url(u)
        } else if let Some(q) = c.one_of(&[
            ("open-quote", Content::OpenQuote),
            ("close-quote", Content::CloseQuote),
            ("no-open-quote", Content::SkipQuote { open: true }),
            ("no-close-quote", Content::SkipQuote { open: false }),
        ]) {
            q
        } else {
            let (name, mut a) = c.function()?;
            let name = name.to_ascii_lowercase();
            let arg: Rc<str> = a.ident().filter(|n| name == "attr" || !["inherit", "initial", "unset", "revert", "revert-layer", "default", "none"].iter().any(|w| n.eq_ignore_ascii_case(w)))?.into();
            let separator = if name == "counters" { Some(a.comma().then(|| a.string())??.into()) } else { None };
            let style = if name == "attr" || !a.comma() {
                Numbering::Name("decimal".into())
            } else if a.keyword("none") {
                Numbering::Text("".into())
            } else {
                Numbering::parse(&mut a).filter(|n| a.done() && !matches!(n, Numbering::Text(_)))?
            };
            match name.as_str() {
                "attr" => Content::Attr(arg),
                "counter" | "counters" => Content::Counter(arg, separator, style),
                _ => return None,
            }
        });
    }
    // Pusty tekst też tworzy pudełko, więc lista nie może być pusta.
    Some(Some(out.into()))
}

/// Whether an element that supports these colour schemes is a dark one. `None` when it names none of the two.
pub(crate) fn prefers<'a>(words: impl Iterator<Item = &'a str>) -> Option<bool> {
    let (mut light, mut dark) = (false, false);
    for word in words {
        light |= word.eq_ignore_ascii_case("light");
        dark |= word.eq_ignore_ascii_case("dark");
    }
    (light || dark).then(|| dark && (!light || crate::sheet::dark()))
}
