//! Kolory CSS. Wynikiem jest zawsze sRGB z 8 bitami na kanał.

use crate::values::Cur;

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
}

impl Paint {
    pub fn resolve(self, current: Color) -> Color {
        match self {
            Paint::Current => current,
            Paint::Color(c) => c,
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
buttonface efefef buttontext 000000 field ffffff fieldtext 000000 graytext 808080 highlight 3390ff highlighttext ffffff";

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

    fn channels(self) -> [f32; 3] {
        [self.r, self.g, self.b].map(|v| v as f32 / 255.0)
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
        let mut it = NAMED.split(' ');
        while let (Some(name), Some(hex)) = (it.next(), it.next()) {
            if name.eq_ignore_ascii_case(s) {
                return Color::from_hex(hex);
            }
        }
        None
    }
}

fn to_linear(c: f32) -> f32 {
    if c.abs() <= 0.04045 { c / 12.92 } else { c.signum() * ((c.abs() + 0.055) / 1.055).powf(2.4) }
}

fn to_gamma(c: f32) -> f32 {
    if c.abs() <= 0.0031308 { c * 12.92 } else { c.signum() * (1.055 * c.abs().powf(1.0 / 2.4) - 0.055) }
}

fn mul(m: [[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    m.map(|r| r[0] * v[0] + r[1] * v[1] + r[2] * v[2])
}

fn oklab_to_rgb(lab: [f32; 3]) -> [f32; 3] {
    let lms = mul(
        [[1.0, 0.396_337_78, 0.215_803_76], [1.0, -0.105_561_346, -0.063_854_17], [1.0, -0.089_484_18, -1.291_485_5]],
        lab,
    )
    .map(|v| v * v * v);
    mul(
        [[4.076_741_7, -3.307_711_6, 0.230_969_94], [-1.268_438, 2.609_757_4, -0.341_319_38], [-0.004_196_086_3, -0.703_418_6, 1.707_614_7]],
        lms,
    )
    .map(to_gamma)
}

fn rgb_to_oklab(c: [f32; 3]) -> [f32; 3] {
    let lms = mul(
        [[0.412_221_46, 0.536_332_55, 0.051_445_995], [0.211_903_5, 0.680_699_5, 0.107_396_96], [0.088_302_46, 0.281_718_85, 0.629_978_7]],
        c.map(to_linear),
    )
    .map(f32::cbrt);
    mul(
        [[0.210_454_26, 0.793_617_8, -0.004_072_047], [1.977_998_5, -2.428_592_2, 0.450_593_7], [0.025_904_037, 0.782_771_77, -0.808_675_77]],
        lms,
    )
}

/// CIE Lab (D50) na sRGB.
fn lab_to_rgb([l, a, b]: [f32; 3]) -> [f32; 3] {
    let fy = (l + 16.0) / 116.0;
    let f = |t: f32| if t > 6.0 / 29.0 { t * t * t } else { (116.0 * t - 16.0) / (24389.0 / 27.0) };
    let xyz = [f(fy + a / 500.0) * 0.964_295_7, f(fy), f(fy - b / 200.0) * 0.825_104_6];
    mul(
        [[3.134_136, -1.617_386_3, -0.490_662_2], [-0.978_795_47, 1.916_254_4, 0.033_442_87], [0.071_955_39, -0.228_976_76, 1.405_386]],
        xyz,
    )
    .map(to_gamma)
}

fn hsl_to_rgb([h, s, l]: [f32; 3]) -> [f32; 3] {
    let a = s * l.min(1.0 - l);
    [0.0, 8.0, 4.0].map(|n| {
        let k = (n + h / 30.0).rem_euclid(12.0);
        l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
    })
}

fn polar([l, c, h]: [f32; 3]) -> [f32; 3] {
    [l, c * h.to_radians().cos(), c * h.to_radians().sin()]
}

/// Kolor z wartości CSS. Pozycja w `c` przesuwa się tylko przy sukcesie.
pub fn parse(c: &mut Cur) -> Option<Paint> {
    if let Some(p) = c.try_ident(|s| {
        if s.eq_ignore_ascii_case("currentcolor") { Some(Paint::Current) } else { Color::from_name(s).map(Paint::Color) }
    }) {
        return Some(p);
    }
    if let Some(h) = c.hash() {
        return Color::from_hex(&h).map(Paint::Color);
    }
    let (name, mut args) = c.function()?;
    let name = name.to_ascii_lowercase();
    if name == "light-dark" {
        return parse(&mut args);
    }
    if name == "color-mix" {
        return mix(&mut args).map(Paint::Color);
    }
    if name == "color" {
        let space = args.ident()?.to_ascii_lowercase();
        let v = [args.channel(1.0)?, args.channel(1.0)?, args.channel(1.0)?];
        let rgb = match space.as_str() {
            "srgb" => v,
            "srgb-linear" => v.map(to_gamma),
            "display-p3" => mul(
                [[1.224_940_2, -0.224_940_4, 0.0], [-0.042_056_955, 1.042_057_1, 0.0], [-0.019_637_555, -0.078_636_04, 1.098_273_6]],
                v.map(to_linear),
            )
            .map(to_gamma),
            _ => return None,
        };
        return Some(Paint::Color(Color::from_f32(rgb, alpha(&mut args)?)));
    }
    // Skala procentów dla każdego kanału. `None` oznacza kąt.
    let scale: [Option<f32>; 3] = match name.as_str() {
        "rgb" | "rgba" => [Some(255.0); 3],
        "hsl" | "hsla" | "hwb" => [None, Some(100.0), Some(100.0)],
        "lab" => [Some(100.0), Some(125.0), Some(125.0)],
        "lch" => [Some(100.0), Some(150.0), None],
        "oklab" => [Some(1.0), Some(0.4), Some(0.4)],
        "oklch" => [Some(1.0), Some(0.4), None],
        _ => return None,
    };
    let mut v = [0.0; 3];
    for (i, s) in scale.into_iter().enumerate() {
        if i > 0 {
            args.comma();
        }
        v[i] = match s {
            Some(s) => args.channel(s)?,
            None => args.angle_or_number()?,
        };
    }
    let a = alpha(&mut args)?;
    let pct = |v: [f32; 3]| [v[0], (v[1] / 100.0).clamp(0.0, 1.0), (v[2] / 100.0).clamp(0.0, 1.0)];
    let rgb = match name.as_str() {
        "rgb" | "rgba" => v.map(|c| c / 255.0),
        "hsl" | "hsla" => hsl_to_rgb(pct(v)),
        "hwb" => {
            let [h, w, b] = pct(v);
            if w + b >= 1.0 { [w / (w + b); 3] } else { hsl_to_rgb([h, 1.0, 0.5]).map(|c| c * (1.0 - w - b) + w) }
        }
        "lab" => lab_to_rgb(v),
        "lch" => lab_to_rgb(polar(v)),
        "oklab" => oklab_to_rgb(v),
        _ => oklab_to_rgb(polar(v)),
    };
    Some(Paint::Color(Color::from_f32(rgb, a)))
}

fn alpha(args: &mut Cur) -> Option<f32> {
    if !args.done() {
        let _ = args.delim('/') || args.comma();
        let a = args.channel(1.0)?;
        return args.done().then_some(a);
    }
    Some(1.0)
}

fn mix(args: &mut Cur) -> Option<Color> {
    args.keyword("in").then_some(())?;
    let space = args.ident()?.to_ascii_lowercase();
    while !args.comma() {
        args.ident()?; // Np. `shorter hue`.
    }
    let side = |args: &mut Cur| {
        let before = args.percent();
        let Paint::Color(c) = parse(args)? else { return None };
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
    if sum <= 0.0 {
        return None;
    }
    let (wa, wb) = (pa / sum, pb / sum);
    let (aa, ab) = (a.a as f32 / 255.0, b.a as f32 / 255.0);
    let alpha = aa * wa + ab * wb;
    // Przestrzenie inne niż sRGB mieszamy w Oklab: to domyślna przestrzeń CSS i najbliższe przybliżenie.
    let srgb = space == "srgb";
    let conv = |c: Color| if srgb { c.channels() } else { rgb_to_oklab(c.channels()) };
    let (ca, cb) = (conv(a), conv(b));
    let mixed = [0, 1, 2].map(|i| if alpha > 0.0 { (ca[i] * aa * wa + cb[i] * ab * wb) / alpha } else { 0.0 });
    Some(Color::from_f32(if srgb { mixed } else { oklab_to_rgb(mixed) }, alpha * sum.min(1.0)))
}
