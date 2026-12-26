//! Kolory CSS. Wynikiem jest zawsze sRGB z 8 bitami na kanał.

use crate::{
    lexer::{Lexer, Token},
    values::{Cur, Units},
};
use std::sync::RwLock;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

/// Kolor, który może odwoływać się do `color` elementu.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Paint {
    Current,
    Color(Color),
    /// Wyrażenie z `currentColor` w środku, np. `rgb(from currentColor r g b)`: numer jego zapisu w [`LATE`].
    /// Element, który je odziedziczy, liczy je od własnego koloru tekstu.
    Late(u32),
}

/// Różne wyrażenia z `currentColor` i to, czy obowiązuje w nich ciemny wariant. Na stronie jest ich najwyżej kilka.
static LATE: RwLock<Vec<(Box<str>, bool)>> = RwLock::new(Vec::new());

impl Paint {
    pub fn resolve(self, current: Color) -> Color {
        match self {
            Paint::Current => current,
            Paint::Color(c) => c,
            Paint::Late(i) => {
                let all = LATE.read().unwrap();
                let (text, dark) = &all[i as usize];
                raw(&mut Cur::new(text, Units { current, dark: *dark, ..Units::new(16.0) })).map_or(current, Raw::color)
            }
        }
    }
}

const NAMED: &str = "aliceblue f0f8ff antiquewhite faebd7 aqua 00ffff aquamarine 7fffd4 azure f0ffff beige f5f5dc \
bisque ffe4c4 black 000000 blanchedalmond ffebcd blue 0000ff blueviolet 8a2be2 brown a52a2a burlywood deb887 \
cadetblue 5f9ea0 chartreuse 7fff00 chocolate d2691e coral ff7f50 cornflowerblue 6495ed cornsilk fff8dc crimson dc143c \
cyan 00ffff darkblue 00008b darkcyan 008b8b darkgoldenrod b8860b darkgray a9a9a9 darkgreen 006400 darkgrey a9a9a9 \
darkkhaki bdb76b darkmagenta 8b008b darkolivegreen 556b2f darkorange ff8c00 darkorchid 9932cc darkred 8b0000 \
darksalmon e9967a darkseagreen 8fbc8f darkslateblue 483d8b darkslategray 2f4f4f darkslategrey 2f4f4f \
darkturquoise 00ced1 darkviolet 9400d3 deeppink ff1493 deepskyblue 00bfff dimgray 696969 dimgrey 696969 \
dodgerblue 1e90ff firebrick b22222 floralwhite fffaf0 forestgreen 228b22 fuchsia ff00ff gainsboro dcdcdc \
ghostwhite f8f8ff gold ffd700 goldenrod daa520 gray 808080 green 008000 greenyellow adff2f grey 808080 honeydew f0fff0 \
hotpink ff69b4 indianred cd5c5c indigo 4b0082 ivory fffff0 khaki f0e68c lavender e6e6fa lavenderblush fff0f5 \
lawngreen 7cfc00 lemonchiffon fffacd lightblue add8e6 lightcoral f08080 lightcyan e0ffff lightgoldenrodyellow fafad2 \
lightgray d3d3d3 lightgreen 90ee90 lightgrey d3d3d3 lightpink ffb6c1 lightsalmon ffa07a lightseagreen 20b2aa \
lightskyblue 87cefa lightslategray 778899 lightslategrey 778899 lightsteelblue b0c4de lightyellow ffffe0 lime 00ff00 \
limegreen 32cd32 linen faf0e6 magenta ff00ff maroon 800000 mediumaquamarine 66cdaa mediumblue 0000cd \
mediumorchid ba55d3 mediumpurple 9370db mediumseagreen 3cb371 mediumslateblue 7b68ee mediumspringgreen 00fa9a \
mediumturquoise 48d1cc mediumvioletred c71585 midnightblue 191970 mintcream f5fffa mistyrose ffe4e1 moccasin ffe4b5 \
navajowhite ffdead navy 000080 oldlace fdf5e6 olive 808000 olivedrab 6b8e23 orange ffa500 orangered ff4500 orchid da70d6 \
palegoldenrod eee8aa palegreen 98fb98 paleturquoise afeeee palevioletred db7093 papayawhip ffefd5 peachpuff ffdab9 \
peru cd853f pink ffc0cb plum dda0dd powderblue b0e0e6 purple 800080 rebeccapurple 663399 red ff0000 rosybrown bc8f8f \
royalblue 4169e1 saddlebrown 8b4513 salmon fa8072 sandybrown f4a460 seagreen 2e8b57 seashell fff5ee sienna a0522d \
silver c0c0c0 skyblue 87ceeb slateblue 6a5acd slategray 708090 slategrey 708090 snow fffafa springgreen 00ff7f \
steelblue 4682b4 tan d2b48c teal 008080 thistle d8bfd8 tomato ff6347 turquoise 40e0d0 violet ee82ee wheat f5deb3 \
white ffffff whitesmoke f5f5f5 yellow ffff00 yellowgreen 9acd32 canvas ffffff canvastext 000000 linktext 0000ee \
buttonface efefef buttontext 000000 field ffffff fieldtext 000000 graytext 808080 highlight 3390ff highlighttext ffffff \
accentcolor 0075ff accentcolortext ffffff activetext ff0000 buttonborder 000000 mark ffff00 marktext 000000 selecteditem 3390ff \
selecteditemtext ffffff visitedtext 551a8b \
activeborder 000000 activecaption ffffff appworkspace ffffff background ffffff buttonhighlight efefef buttonshadow efefef \
captiontext 000000 inactiveborder 000000 inactivecaption ffffff inactivecaptiontext 808080 infobackground ffffff infotext 000000 \
menu ffffff menutext 000000 scrollbar ffffff threeddarkshadow 000000 threedface efefef threedhighlight 000000 \
threedlightshadow 000000 threedshadow 000000 window ffffff windowframe 000000 windowtext 000000";

/// The colours of the system for an element with a dark scheme, as in Chrome. The rest is the same in both.
const DARK: &str = "canvas 121212 canvastext ffffff linktext 9e9eff visitedtext d0adf0 buttonface 6b6b6b buttontext ffffff buttonborder ffffff \
field 3b3b3b fieldtext ffffff selecteditem 99c8ff selecteditemtext 3b3b3b highlight 0041c6cc activeborder ffffff activecaption 121212 \
appworkspace 121212 background 121212 buttonhighlight 6b6b6b buttonshadow 6b6b6b captiontext ffffff inactiveborder ffffff inactivecaption 121212 \
infobackground 121212 infotext ffffff menu 121212 menutext ffffff scrollbar 121212 threeddarkshadow ffffff threedface 6b6b6b \
threedhighlight ffffff threedlightshadow ffffff threedshadow ffffff window 121212 windowframe ffffff windowtext ffffff";

impl Color {
    pub const BLACK: Color = Color::rgb(0, 0, 0);
    pub const WHITE: Color = Color::rgb(255, 255, 255);
    pub const TRANSPARENT: Color = Color { r: 0, g: 0, b: 0, a: 0 };

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Color { r, g, b, a: 255 }
    }

    fn from_f32(c: [f32; 3], a: f32) -> Self {
        let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        Color { r: q(c[0]), g: q(c[1]), b: q(c[2]), a: q(a) }
    }

    pub fn from_hex(s: &str) -> Option<Self> {
        let d: Vec<u8> = s.chars().map(|c| c.to_digit(16).map(|d| d as u8)).collect::<Option<_>>()?;
        let pair = |i: usize| d[2 * i] * 16 + d[2 * i + 1];
        Some(match d.len() {
            3 | 4 => Color { r: d[0] * 17, g: d[1] * 17, b: d[2] * 17, a: d.get(3).map_or(255, |a| a * 17) },
            6 | 8 => Color { r: pair(0), g: pair(1), b: pair(2), a: if d.len() == 8 { pair(3) } else { 255 } },
            _ => return None,
        })
    }

    pub fn from_name(s: &str) -> Option<Self> {
        if s.eq_ignore_ascii_case("transparent") {
            return Some(Color::TRANSPARENT);
        }
        Color::listed(NAMED, s)
    }

    fn listed(all: &str, s: &str) -> Option<Self> {
        let mut it = all.split(' ');
        while let (Some(name), Some(hex)) = (it.next(), it.next()) {
            if name.eq_ignore_ascii_case(s) {
                return Color::from_hex(hex);
            }
        }
        None
    }
}

/// Przestrzeń barw: składowe mają takie zakresy jak w zapisie CSS, a kąty są w stopniach.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Space {
    Srgb,
    Linear,
    P3,
    P3Linear,
    A98,
    Prophoto,
    Rec2020,
    Xyz50,
    Xyz65,
    Lab,
    Lch,
    Oklab,
    Oklch,
    Hsl,
    Hwb,
}

/// Nazwy z `color()` i z interpolacji.
const SPACES: &[(&str, Space)] = &[
    ("srgb", Space::Srgb), ("srgb-linear", Space::Linear), ("display-p3", Space::P3), ("display-p3-linear", Space::P3Linear), ("a98-rgb", Space::A98), ("prophoto-rgb", Space::Prophoto),
    ("rec2020", Space::Rec2020), ("xyz", Space::Xyz65), ("xyz-d65", Space::Xyz65), ("xyz-d50", Space::Xyz50), ("lab", Space::Lab), ("lch", Space::Lch),
    ("oklab", Space::Oklab), ("oklch", Space::Oklch), ("hsl", Space::Hsl), ("hwb", Space::Hwb),
];

type Rows = [[f32; 3]; 3];

const XYZ65: Rows = [[3.240_97, -1.537_383_2, -0.498_610_76], [-0.969_243_65, 1.875_967_5, 0.041_555_06], [0.055_630_08, -0.203_976_96, 1.056_971_5]];
const XYZ50: Rows = [[3.134_136, -1.617_386_3, -0.490_662_2], [-0.978_795_47, 1.916_254_4, 0.033_442_87], [0.071_955_39, -0.228_976_76, 1.405_386]];
const P3: Rows = [[1.224_940_2, -0.224_940_4, 0.0], [-0.042_056_955, 1.042_057_1, 0.0], [-0.019_637_555, -0.078_636_04, 1.098_273_6]];
const A98: Rows = [[1.398_355_7, -0.398_355_7, 0.0], [0.0, 1.0, 0.0], [0.0, -0.042_928_93, 1.042_929]];
const PROPHOTO: Rows = [[2.034_367_6, -0.727_634_4, -0.306_733_2], [-0.228_826_79, 1.231_753_4, -0.002_926_598], [-0.008_558_424, -0.153_268_2, 1.161_826_6]];
const REC2020: Rows = [[1.660_491, -0.587_641_1, -0.072_849_9], [-0.124_550_47, 1.132_899_9, -0.008_349_42], [-0.018_150_76, -0.100_578_9, 1.118_729_7]];
const OKLAB: Rows = [[1.0, 0.396_337_78, 0.215_803_76], [1.0, -0.105_561_346, -0.063_854_17], [1.0, -0.089_484_18, -1.291_485_5]];
const LMS: Rows = [[4.076_741_7, -3.307_711_6, 0.230_969_94], [-1.268_438, 2.609_757_4, -0.341_319_38], [-0.004_196_086_3, -0.703_418_6, 1.707_614_7]];

fn mul(m: &Rows, v: [f32; 3]) -> [f32; 3] {
    m.map(|r| r[0] * v[0] + r[1] * v[1] + r[2] * v[2])
}

/// Rozwiązuje `m * x = v`, więc każda macierz wystarcza w jednym kierunku.
fn solve(m: &Rows, v: [f32; 3]) -> [f32; 3] {
    let cross = |a: [f32; 3], b: [f32; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let c = [0, 1, 2].map(|i| [m[0][i], m[1][i], m[2][i]]);
    let det = dot(c[0], cross(c[1], c[2]));
    [dot(v, cross(c[1], c[2])) / det, dot(c[0], cross(v, c[2])) / det, dot(c[0], cross(c[1], v)) / det]
}

/// Krzywa jasności `f` rozszerzona na wartości ujemne.
fn odd(v: f32, f: impl Fn(f32) -> f32) -> f32 {
    f(v.abs()).copysign(v)
}

pub fn to_linear(c: f32) -> f32 {
    odd(c, |c| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) })
}

pub fn to_gamma(c: f32) -> f32 {
    odd(c, |c| if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 })
}

fn from_polar([l, c, h]: [f32; 3]) -> [f32; 3] {
    let (sin, cos) = h.to_radians().sin_cos();
    [l, c * cos, c * sin]
}

/// Odcień szarości nie istnieje, więc przyjmuje go od drugiego koloru.
fn to_polar([l, a, b]: [f32; 3], gray: f32) -> [f32; 3] {
    let c = a.hypot(b);
    [l, c, if c < gray { f32::NAN } else { b.atan2(a).to_degrees().rem_euclid(360.0) }]
}

fn hsl_to_rgb([h, s, l]: [f32; 3]) -> [f32; 3] {
    let (s, l) = ((s / 100.0).max(0.0), l / 100.0);
    let a = s * l.min(1.0 - l);
    [0.0, 8.0, 4.0].map(|n| {
        let k = (n + h / 30.0).rem_euclid(12.0);
        l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
    })
}

fn rgb_to_hsl(c: [f32; 3]) -> [f32; 3] {
    let (max, min) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
    let (l, d) = ((max + min) / 2.0, max - min);
    if d < 1e-4 {
        return [f32::NAN, 0.0, l * 100.0];
    }
    let h = if max == c[0] { (c[1] - c[2]) / d } else if max == c[1] { (c[2] - c[0]) / d + 2.0 } else { (c[0] - c[1]) / d + 4.0 };
    [(h * 60.0).rem_euclid(360.0), d / (1.0 - (2.0 * l - 1.0).abs()).max(1e-6) * 100.0, l * 100.0]
}

impl Space {
    /// Numer składowej, która jest kątem.
    fn hue(self) -> Option<usize> {
        match self {
            Space::Hsl | Space::Hwb => Some(0),
            Space::Lch | Space::Oklch => Some(2),
            _ => None,
        }
    }

    /// Wartość, którą zapisuje się jako 100%.
    fn scale(self) -> [f32; 3] {
        match self {
            Space::Hsl | Space::Hwb => [360.0, 100.0, 100.0],
            Space::Lab => [100.0, 125.0, 125.0],
            Space::Lch => [100.0, 150.0, 360.0],
            Space::Oklab => [1.0, 0.4, 0.4],
            Space::Oklch => [1.0, 0.4, 360.0],
            _ => [1.0; 3],
        }
    }

    /// Nazwy składowych w składni `from`.
    fn names(self) -> [&'static str; 3] {
        match self {
            Space::Hsl => ["h", "s", "l"],
            Space::Hwb => ["h", "w", "b"],
            Space::Lab | Space::Oklab => ["l", "a", "b"],
            Space::Lch | Space::Oklch => ["l", "c", "h"],
            Space::Xyz50 | Space::Xyz65 => ["x", "y", "z"],
            _ => ["r", "g", "b"],
        }
    }

    /// Do liniowego sRGB bez przycinania. Przez nie przechodzi każda zamiana.
    fn linear(self, v: [f32; 3]) -> [f32; 3] {
        let v = v.map(|v| if v.is_nan() { 0.0 } else { v });
        match self {
            Space::Srgb => v.map(to_linear),
            Space::Linear => v,
            Space::P3 => mul(&P3, v.map(to_linear)),
            Space::P3Linear => mul(&P3, v),
            Space::A98 => mul(&A98, v.map(|v| odd(v, |v| v.powf(563.0 / 256.0)))),
            Space::Prophoto => mul(&PROPHOTO, v.map(|v| odd(v, |v| if v < 16.0 / 512.0 { v / 16.0 } else { v.powf(1.8) }))),
            Space::Rec2020 => mul(&REC2020, v.map(|v| odd(v, |v| v.powf(2.4)))),
            Space::Xyz50 => mul(&XYZ50, v),
            Space::Xyz65 => mul(&XYZ65, v),
            Space::Lab => {
                let fy = (v[0] + 16.0) / 116.0;
                let f = |t: f32| if t > 6.0 / 29.0 { t * t * t } else { (116.0 * t - 16.0) / (24389.0 / 27.0) };
                mul(&XYZ50, [f(fy + v[1] / 500.0) * 0.964_295_7, f(fy), f(fy - v[2] / 200.0) * 0.825_104_6])
            }
            Space::Oklab => mul(&LMS, mul(&OKLAB, v).map(|v| v * v * v)),
            Space::Lch => Space::Lab.linear(from_polar(v)),
            Space::Oklch => Space::Oklab.linear(from_polar(v)),
            Space::Hsl => hsl_to_rgb(v).map(to_linear),
            Space::Hwb => {
                let [h, w, b] = [v[0], v[1] / 100.0, v[2] / 100.0];
                let rgb = if w + b >= 1.0 { [w / (w + b); 3] } else { hsl_to_rgb([h, 100.0, 50.0]).map(|c| c * (1.0 - w - b) + w) };
                rgb.map(to_linear)
            }
        }
    }

    fn from_linear(self, v: [f32; 3]) -> [f32; 3] {
        match self {
            Space::Srgb => v.map(to_gamma),
            Space::Linear => v,
            Space::P3 => solve(&P3, v).map(to_gamma),
            Space::P3Linear => solve(&P3, v),
            Space::A98 => solve(&A98, v).map(|v| odd(v, |v| v.powf(256.0 / 563.0))),
            Space::Prophoto => solve(&PROPHOTO, v).map(|v| odd(v, |v| if v < 1.0 / 512.0 { v * 16.0 } else { v.powf(1.0 / 1.8) })),
            Space::Rec2020 => solve(&REC2020, v).map(|v| odd(v, |v| v.powf(1.0 / 2.4))),
            Space::Xyz50 => solve(&XYZ50, v),
            Space::Xyz65 => solve(&XYZ65, v),
            Space::Lab => {
                let xyz = solve(&XYZ50, v);
                let f = |t: f32| if t > 216.0 / 24389.0 { t.cbrt() } else { (24389.0 / 27.0 * t + 16.0) / 116.0 };
                let [x, y, z] = [f(xyz[0] / 0.964_295_7), f(xyz[1]), f(xyz[2] / 0.825_104_6)];
                [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
            }
            Space::Oklab => solve(&OKLAB, solve(&LMS, v).map(f32::cbrt)),
            Space::Lch => to_polar(Space::Lab.from_linear(v), 0.02),
            Space::Oklch => to_polar(Space::Oklab.from_linear(v), 1e-4),
            Space::Hsl => rgb_to_hsl(v.map(to_gamma)),
            Space::Hwb => {
                let c = v.map(to_gamma);
                [rgb_to_hsl(c)[0], c[0].min(c[1]).min(c[2]) * 100.0, (1.0 - c[0].max(c[1]).max(c[2])) * 100.0]
            }
        }
    }
}

/// Kolor w zapisie autora, przed przycięciem do sRGB. Brak składowej (`none`) to NaN.
#[derive(Clone, Copy, Debug)]
pub struct Raw {
    space: Space,
    v: [f32; 3],
    a: f32,
    /// Dawny zapis: takie kolory mieszają się w gradientach w sRGB, a nowsze w Oklab.
    pub legacy: bool,
}

impl From<Color> for Raw {
    fn from(c: Color) -> Raw {
        Raw { space: Space::Srgb, v: [c.r, c.g, c.b].map(|v| v as f32 / 255.0), a: c.a as f32 / 255.0, legacy: true }
    }
}

impl Raw {
    fn to(self, space: Space) -> Raw {
        if self.space == space { self } else { Raw { space, v: space.from_linear(self.space.linear(self.v)), ..self } }
    }

    /// Zapis, w jakim `<canvas>` oddaje kolor: dawne kolory jako `#rrggbb`, nowe we własnej przestrzeni.
    pub fn canvas_text(self) -> String {
        if self.legacy || matches!(self.space, Space::Hsl | Space::Hwb) {
            let c = self.color();
            return if c.a == 255 { format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b) } else { c.css() };
        }
        let one = |v: f32| if v.is_nan() { "none".into() } else { crate::number(v) };
        let v = self.v.map(one).join(" ");
        let alpha = if self.a == 1.0 { String::new() } else { format!(" / {}", one(self.a)) };
        let name = SPACES.iter().find(|s| s.1 == self.space).map_or("srgb", |s| s.0);
        let name = if name == "xyz" { "xyz-d65" } else { name };
        if matches!(self.space, Space::Lab | Space::Lch | Space::Oklab | Space::Oklch) { format!("{name}({v}{alpha})") } else { format!("color({name} {v}{alpha})") }
    }

    pub fn color(self) -> Color {
        let light = matches!(self.space, Space::Lab | Space::Lch | Space::Oklab | Space::Oklch).then(|| self.v[0] / self.space.scale()[0]);
        // Najjaśniejszy i najciemniejszy kolor to biel i czerń bez względu na barwę.
        let v = if light.is_some_and(|l| !(1e-5..1.0 - 1e-5).contains(&l)) {
            [light.unwrap(); 3]
        } else if self.space == Space::Srgb {
            self.v
        } else { self.space.linear(self.v).map(to_gamma) };
        Color::from_f32(v, if self.a.is_nan() { 0.0 } else { self.a })
    }
}

/// Przestrzeń, w której mieszają się kolory, i kierunek obrotu odcienia.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Method {
    pub space: Space,
    hue: Hue,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Hue {
    Shorter,
    Longer,
    Increasing,
    Decreasing,
}

impl Method {
    pub const OKLAB: Method = Method { space: Space::Oklab, hue: Hue::Shorter };
    pub const SRGB: Method = Method { space: Space::Srgb, hue: Hue::Shorter };

    /// `in oklch longer hue`. Bez słowa `in` nie zużywa niczego.
    pub fn parse(c: &mut Cur) -> Option<Method> {
        c.attempt(|c| {
            c.keyword("in").then_some(())?;
            let space = c.one_of(SPACES)?;
            let hue = c.one_of(&[("shorter", Hue::Shorter), ("longer", Hue::Longer), ("increasing", Hue::Increasing), ("decreasing", Hue::Decreasing)]);
            if hue.is_some() {
                (space.hue().is_some() && c.keyword("hue")).then_some(())?;
            }
            Some(Method { space, hue: hue.unwrap_or(Hue::Shorter) })
        })
    }

    /// Droga między odcieniami w stopniach.
    fn arc(self, from: f32, to: f32) -> f32 {
        let d = (to - from).rem_euclid(360.0);
        match self.hue {
            Hue::Shorter if d > 180.0 => d - 360.0,
            Hue::Longer if d == 0.0 => 360.0,
            Hue::Longer if d < 180.0 => d - 360.0,
            Hue::Decreasing if d > 0.0 => d - 360.0,
            _ => d,
        }
    }

    /// Na ile odcinków podzielić przejście, żeby proste mieszanie w sRGB nie różniło się od niego widocznie.
    /// Co 5 stopni trafiamy dokładnie w załamania koła barw.
    pub fn steps(self, a: Raw, b: Raw) -> usize {
        let arc = self.space.hue().map_or(0.0, |h| {
            let (a, b) = (a.to(self.space).v[h], b.to(self.space).v[h]);
            // Brakujący odcień jest taki sam jak ten drugi.
            if a.is_nan() || b.is_nan() { self.arc(0.0, 0.0) } else { self.arc(a, b) }
        });
        // Im dalsze kolory, tym bardziej wygina się droga między nimi, najmocniej przy zerowej składowej.
        let (a, b) = (a.to(Space::Srgb).v, b.to(Space::Srgb).v);
        let far = (0..3).map(|i| (a[i] - b[i]).abs()).fold(0.0, f32::max).min(1.0);
        let least = if arc != 0.0 { 20 } else { 8 + (far * 72.0) as usize };
        ((arc.abs() / 5.0).round() as usize).max(least)
    }

    /// Kolor w ułamku `t` drogi od `a` do `b`.
    pub fn mix(self, a: Raw, b: Raw, t: f32) -> Raw {
        let (mut p, mut q) = (a.to(self.space), b.to(self.space));
        // Składowa, której nie ma jeden z kolorów, pochodzi z drugiego.
        for i in 0..3 {
            if p.v[i].is_nan() {
                p.v[i] = q.v[i];
            }
            if q.v[i].is_nan() {
                q.v[i] = p.v[i];
            }
        }
        let (pa, qa) = (if p.a.is_nan() { q.a } else { p.a }, if q.a.is_nan() { p.a } else { q.a });
        if let Some(h) = self.space.hue() {
            q.v[h] = p.v[h] + self.arc(p.v[h], q.v[h]);
        }
        let alpha = pa + (qa - pa) * t;
        let v = std::array::from_fn(|i| {
            if Some(i) == self.space.hue() {
                p.v[i] + (q.v[i] - p.v[i]) * t
            } else if alpha > 0.0 {
                (p.v[i] * pa * (1.0 - t) + q.v[i] * qa * t) / alpha
            } else {
                p.v[i]
            }
        });
        Raw { space: self.space, v, a: alpha, legacy: false }
    }
}

/// Kolor z wartości CSS. Pozycja w `c` przesuwa się tylko przy sukcesie.
pub fn parse(c: &mut Cur) -> Option<Paint> {
    if c.keyword("currentcolor") {
        return Some(Paint::Current);
    }
    let from = c.rest();
    let color = raw(c)?.color();
    let text = from[..from.len() - c.rest().len()].trim();
    if !text.ends_with(')') || !text.to_ascii_lowercase().contains("currentcolor") {
        return Some(Paint::Color(color));
    }
    let mut all = LATE.write().unwrap();
    let at = all.iter().position(|l| *l.0 == *text && l.1 == c.units.dark);
    // Skrypt, który w kółko wymyśla nowe wyrażenia, nie może zająć pamięci.
    if at.is_none() && all.len() >= 1000 {
        return Some(Paint::Color(color));
    }
    Some(Paint::Late(at.unwrap_or_else(|| {
        all.push((text.into(), c.units.dark));
        all.len() - 1
    }) as u32))
}

/// Jak `parse`, ale `currentColor` zamienia od razu na kolor tekstu elementu.
pub fn raw(c: &mut Cur) -> Option<Raw> {
    let (current, dark) = (c.units.current, c.units.dark);
    let known = |s: &str| if dark { Color::listed(DARK, s) } else { None }.or_else(|| Color::from_name(s));
    if let Some(p) = c.try_ident(|s| if s.eq_ignore_ascii_case("currentcolor") { Some(current) } else { known(s) }) {
        return Some(p.into());
    }
    if let Some(h) = c.hash() {
        return Color::from_hex(&h).map(Into::into);
    }
    c.attempt(|c| {
        let (name, mut args) = c.function()?;
        function(&name.to_ascii_lowercase(), &mut args)
    })
}

fn function(name: &str, args: &mut Cur) -> Option<Raw> {
    match name {
        "light-dark" => {
            let light = raw(args)?;
            args.comma().then_some(())?;
            let dark = raw(args)?;
            return args.done().then_some(if args.units.dark { dark } else { light });
        }
        "color-mix" => return mix(args),
        "contrast-color" => {
            let l = Space::Xyz65.from_linear(raw(args)?.to(Space::Linear).v)[1];
            return Some(if l > 0.179 { Color::BLACK } else { Color::WHITE }.into());
        }
        _ => {}
    }
    let base = if args.keyword("from") { Some(raw(args)?) } else { None };
    let space = match name {
        "rgb" | "rgba" => Space::Srgb,
        "hsl" | "hsla" => Space::Hsl,
        "color" => args.one_of(SPACES).filter(|s| s.hue().is_none() && !matches!(s, Space::Lab | Space::Oklab))?,
        "hwb" | "lab" | "lch" | "oklab" | "oklch" => args_space(name)?,
        _ => return None,
    };
    // `rgb()` liczy składowe do 255.
    let unit = if name.starts_with("rgb") { 255.0 } else { 1.0 };
    let Some(base) = base else {
        return channels(args, space, unit).map(|r| Raw { legacy: name.starts_with("rgb") || matches!(space, Space::Hsl | Space::Hwb), ..r });
    };
    // Nazwy składowych zastępujemy liczbami, więc resztę, także `calc()`, czyta zwykły kod.
    let base = base.to(space);
    let number = |v: f32| if v.is_nan() { 0.0 } else { v };
    let mut out = String::new();
    let (src, mut l) = (args.rest(), Lexer::new(args.rest()));
    let mut copied = 0;
    loop {
        let at = l.pos;
        let Some(t) = l.next() else { break };
        let Token::Ident(id) = t else { continue };
        let found = space.names().iter().position(|n| id.eq_ignore_ascii_case(n)).map(|i| base.v[i] * unit);
        if let Some(v) = found.or_else(|| id.eq_ignore_ascii_case("alpha").then_some(base.a)) {
            out += &src[copied..at];
            out += &format!("{:.6}", number(v));
            copied = l.pos;
        }
    }
    out += &src[copied..];
    let mut c = Cur::new(&out, args.units);
    // Pominięta alfa pochodzi z koloru wyjściowego.
    channels(&mut c, space, unit).map(|r| if out.contains('/') { r } else { Raw { a: base.a, ..r } })
}

fn args_space(name: &str) -> Option<Space> {
    SPACES.iter().find(|s| s.0 == name).map(|s| s.1)
}

/// Trzy składowe i alfa.
fn channels(args: &mut Cur, space: Space, unit: f32) -> Option<Raw> {
    let mut v = [0.0; 3];
    // Dawny zapis z przecinkami nie miesza liczb z procentami, nie zna `none`, a w `hsl()` wymaga procentów.
    let (mut commas, mut percents, mut none) = (0, 0, false);
    for (i, scale) in space.scale().into_iter().enumerate() {
        if i > 0 {
            commas += args.comma() as usize;
        }
        percents += args.clone().percent().is_some() as usize;
        v[i] = if args.keyword("none") {
            none = true;
            f32::NAN
        } else if Some(i) == space.hue() {
            args.angle_or_number()?
        } else {
            args.channel(scale * unit)? / unit
        };
    }
    let legacy = match space {
        Space::Srgb => unit == 255.0 && percents % 3 == 0,
        Space::Hsl => percents == 2,
        _ => false,
    };
    if commas > 0 && (commas != 2 || none || !legacy) {
        return None;
    }
    // Jasność i nasycenie nie wychodzą poza zakres, ale barwa może wyjść poza sRGB.
    match space {
        Space::Hsl => v[1] = v[1].clamp(0.0, 100.0),
        Space::Hwb => (v[1], v[2]) = (v[1].clamp(0.0, 100.0), v[2].clamp(0.0, 100.0)),
        Space::Lab | Space::Lch => v[0] = v[0].clamp(0.0, 100.0),
        Space::Oklab | Space::Oklch => v[0] = v[0].clamp(0.0, 1.0),
        Space::Srgb if unit == 255.0 => v = v.map(|v| v.clamp(0.0, 1.0)),
        _ => {}
    }
    if matches!(space, Space::Lch | Space::Oklch) {
        v[1] = v[1].max(0.0);
    }
    let mut a = 1.0;
    if !args.done() {
        // Przecinek należy do zapisu z przecinkami, a kreska do nowego.
        let slash = args.delim('/');
        if !slash && !args.comma() || slash == (commas > 0) {
            return None;
        }
        a = if args.keyword("none") { f32::NAN } else { args.channel(1.0)?.clamp(0.0, 1.0) };
    }
    args.done().then_some(Raw { space, v, a, legacy: false })
}

fn mix(args: &mut Cur) -> Option<Raw> {
    let method = match Method::parse(args) {
        Some(m) => args.comma().then_some(m)?,
        None => Method::OKLAB,
    };
    let side = |args: &mut Cur| {
        let before = args.percent();
        let c = raw(args)?;
        Some((c, before.or_else(|| args.percent())))
    };
    let (a, pa) = side(args)?;
    args.comma().then_some(())?;
    let (b, pb) = side(args)?;
    let (pa, pb) = match (pa, pb) {
        (None, None) => (0.5, 0.5),
        (Some(a), None) => (a, 1.0 - a),
        (None, Some(b)) => (1.0 - b, b),
        (Some(a), Some(b)) => (a, b),
    };
    let sum = pa + pb;
    if !(sum > 0.0 && args.done()) {
        return None;
    }
    let m = method.mix(a, b, pb / sum);
    Some(Raw { a: m.a * sum.min(1.0), ..m })
}
