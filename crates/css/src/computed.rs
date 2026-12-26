//! Zapis wartości obliczonych jako tekst CSS, np. dla `getComputedStyle`.

use crate::{
    anchor::{Area, Axis, Edge, Extent, Order, Reach, Tactic, Target, Try, Want, Zone},
    color::{Color, Paint},
    counter::Numbering,
    font::{self, FontPalette},
    space,
    style::*,
    values::{Calc, Len},
};
use std::{fmt::Write, rc::Rc};

/// Liczba jak w CSS: najwyżej sześć cyfr znaczących i bez zbędnych zer.
pub fn number(v: f32) -> String {
    if v == 0.0 || !v.is_finite() {
        return "0".into();
    }
    let digits = (5 - v.abs().log10().floor() as i32).clamp(0, 6) as usize;
    let s = format!("{v:.digits$}");
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_owned() } else { s }
}

pub fn px(v: f32) -> String {
    number(v) + "px"
}

impl Color {
    pub fn css(self) -> String {
        let Color { r, g, b, a } = self;
        if a == 255 {
            return format!("rgb({r}, {g}, {b})");
        }
        // Dwie cyfry wystarczą, o ile wracają do tego samego bajtu.
        let two = (a as f32 / 2.55).round() / 100.0;
        let alpha = if (two * 255.0).round() as u8 == a { two } else { (a as f32 / 0.255).round() / 1000.0 };
        format!("rgba({r}, {g}, {b}, {})", number(alpha))
    }
}

pub(crate) fn len(l: &Len) -> String {
    match l {
        Len::Linear { px: 0.0, pct } if *pct == 0.0 && pct.is_sign_negative() => "0%".into(),
        Len::Linear { px: v, pct: 0.0 } => px(*v),
        Len::Linear { px: 0.0, pct } => number(pct * 100.0) + "%",
        Len::Linear { px: v, pct } => format!("calc({}% {} {})", number(pct * 100.0), if *v < 0.0 { '-' } else { '+' }, px(v.abs())),
        Len::Calc(c) => match &**c {
            Calc::Min(v) => format!("min({})", join(v, len, ", ")),
            Calc::Max(v) => format!("max({})", join(v, len, ", ")),
            Calc::Sum(a, b) => format!("calc({} + {})", len(a), len(b)),
            Calc::Mul(a, k) => format!("calc({} * {})", len(a), number(*k)),
            Calc::Anchor(r) => {
                let part = |p: f32, own: bool| match p {
                    0.0 => if own { "self-start" } else { "start" }.into(),
                    1.0 => if own { "self-end" } else { "end" }.into(),
                    0.5 => "center".into(),
                    p => number(p * 100.0) + "%",
                };
                let (name, want) = match r.want {
                    Want::Edge(e) => ("anchor", match e {
                        Edge::Top => "top".into(),
                        Edge::Right => "right".into(),
                        Edge::Bottom => "bottom".into(),
                        Edge::Left => "left".into(),
                        Edge::Inside => "inside".into(),
                        Edge::Outside => "outside".into(),
                        Edge::Part(p, own) => part(p, own),
                    }),
                    Want::Extent(e) => ("anchor-size", match e {
                        Extent::Same => String::new(),
                        Extent::Width => "width".into(),
                        Extent::Height => "height".into(),
                        Extent::Flow(along, own) => format!("{}{}", if own { "self-" } else { "" }, if along { "inline" } else { "block" }),
                    }),
                };
                let head: Vec<&str> = r.name.as_deref().into_iter().chain(Some(&*want)).filter(|s| !s.is_empty()).collect();
                let tail = r.fallback.as_ref().map(len).unwrap_or_default();
                format!("{name}({}{}{tail})", head.join(" "), if tail.is_empty() || head.is_empty() { "" } else { ", " })
            }
        },
    }
}

fn size(s: &Size, auto: &str) -> String {
    match s {
        Size::Auto => auto.into(),
        Size::Len(l) => len(l),
        Size::MinContent => "min-content".into(),
        Size::MaxContent => "max-content".into(),
        Size::FitContent => "fit-content".into(),
        Size::Stretch => "stretch".into(),
        Size::Content => "content".into(),
    }
}

fn hint(h: Hint) -> String {
    let size = h.size.map_or("none".into(), px);
    if h.auto { format!("auto {size}") } else { size }
}

/// Dwie części skrótu. Druga znika, gdy ma wartość początkową.
fn brief(a: String, b: String, start: &str) -> String {
    if b == start { a } else { format!("{a} {b}") }
}

fn word<T: PartialEq>(table: &[(&'static str, T)], v: T) -> String {
    table.iter().find(|t| t.1 == v).map_or("", |t| t.0).into()
}

fn join<T>(v: &[T], f: impl Fn(&T) -> String, by: &str) -> String {
    v.iter().map(f).collect::<Vec<_>>().join(by)
}

fn list<T>(v: &List<T>, f: impl Fn(&T) -> String, empty: &str) -> String {
    v.as_ref().map_or_else(|| empty.into(), |v| join(v, f, ", "))
}

/// Lines of a grid without those at the end that follow from the others: a name stands for both sides, and `auto` for the rest.
fn lines(all: &[String]) -> String {
    let implied = |a: &str| if a.contains(' ') || a.starts_with(|c: char| c == '-' && !a.starts_with("--") || c.is_ascii_digit()) { "auto".to_owned() } else { a.to_owned() };
    let mut n = all.len();
    while n > 1 && all[n - 1] == implied(&all[usize::from(n == 4)]) {
        n -= 1;
    }
    all[..n].join(" / ")
}

fn pair(a: String, b: String) -> String {
    pair_by(a, b, " ")
}

fn pair_by(a: String, b: String, by: &str) -> String {
    if a == b { a } else { a + by + &b }
}

/// Cztery boki w najkrótszym zapisie.
pub fn four(v: [String; 4]) -> String {
    let [t, r, b, l] = v;
    match (r == l, t == b, t == r) {
        (true, true, true) => t,
        (true, true, false) => format!("{t} {r}"),
        (true, false, _) => format!("{t} {r} {b}"),
        _ => format!("{t} {r} {b} {l}"),
    }
}

fn quoted(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

fn track(t: &Track) -> String {
    match t {
        Track::Size(s) => size(s, "auto"),
        Track::Fr(f) => number(*f) + "fr",
        Track::MinMax(a, b) => format!("minmax({}, {})", size(a, "auto"), track(b)),
        Track::FitContent(l) => format!("fit-content({})", len(l)),
    }
}

fn line(l: &GridLine) -> String {
    match l {
        GridLine::Auto => "auto".into(),
        GridLine::Line(n) => n.to_string(),
        GridLine::Span(n, None) => format!("span {n}"),
        GridLine::Span(1, Some(name)) => format!("span {name}"),
        GridLine::Span(n, Some(name)) => format!("span {n} {name}"),
        GridLine::Named(name, None) => name.to_string(),
        GridLine::Named(name, Some(n)) => format!("{n} {name}"),
    }
}

fn part(p: &Part) -> String {
    match p {
        Part::Names(n) => format!("[{}]", n.join(" ")),
        Part::Track(t) => track(t),
        Part::Auto(fit, p) => format!("repeat({}, {})", if *fit { "auto-fit" } else { "auto-fill" }, join(p, part, " ")),
    }
}

fn tracks(t: &Tracks) -> String {
    match (t.subgrid, t.parts.is_empty()) {
        (false, true) => "none".into(),
        (true, true) => "subgrid".into(),
        (subgrid, _) => String::from(if subgrid { "subgrid " } else { "" }) + &join(&t.parts, part, " "),
    }
}

/// Nasze nazwy z przedrostkiem `-rf-` to w CSS dwa słowa, np. `safe center`.
fn align(a: Align) -> String {
    let w = word(Align::TABLE, a);
    w.strip_prefix("-rf-").map(|w| w.replacen('-', " ", 1)).unwrap_or(w)
}

impl Style {
    /// Wartość obliczona właściwości albo `None`, gdy jej nie znamy. Skróty składają się ze swoich części.
    pub fn css(&self, name: &str) -> Option<String> {
        if self.rare.zoomed != 1.0 {
            // Scripts see lengths as the page wrote them.
            let mut s = self.magnified(1.0 / self.rare.zoomed);
            Rc::make_mut(&mut s.rare).zoomed = 1.0;
            return s.css(name);
        }
        let s = self;
        let physical = physical_name(name, s);
        let name = physical.as_deref().unwrap_or(name);
        let color = |p: Paint| p.resolve(s.color).css();
        let kw = |on: bool, a: &str, b: &str| String::from(if on { a } else { b });
        let image = |i: &Image| match i {
            Image::None => "none".into(),
            Image::Url(u) => format!("url({})", quoted(u)),
            Image::Gradient(g) => gradient(g, &color),
        };
        let at = |p: &(Len, Len)| format!("{} {}", len(&p.0), len(&p.1));
        let shadow = |w: &Shadow| {
            let mut out = format!("{} {} {} {}", color(w.color), px(w.x), px(w.y), px(w.blur));
            if name == "box-shadow" {
                let _ = write!(out, " {}", px(w.spread));
            }
            if w.inset { out + " inset" } else { out }
        };
        let width = |w: f32, st: BorderStyle| if st == BorderStyle::None { "0px".into() } else { px(w) };
        let get = |n: &str| self.css(n).unwrap_or_default();
        let variant = |l: &List<font::Feature>| l.as_ref().map_or("normal".into(), |l| font::words(name, l));
        let marker = |m: &Option<Rc<str>>| m.as_ref().map_or("none".into(), |m| format!("url(\"#{m}\")"));
        let counter = |l: &List<(Rc<str>, i32)>| l.as_ref().map_or("none".into(), |l| join(l, |c| format!("{} {}", c.0, c.1), " "));
        let radius = |r: &(Len, Len)| pair(len(&r.0), len(&r.1));
        Some(match name {
            "color" => s.color.css(),
            "font-family" => list(&s.font_family, |f| if f.contains(' ') { quoted(f) } else { f.to_string() }, "\"Times New Roman\""),
            "font-size" => px(s.font_size),
            "font-weight" => s.font_weight.to_string(),
            "font-style" => kw(s.italic, "italic", "normal"),
            "font-palette" => match &s.rare.palette {
                FontPalette::Normal => "normal".into(),
                FontPalette::Light => "light".into(),
                FontPalette::Dark => "dark".into(),
                FontPalette::Named(n) => n.to_string(),
            },
            "font-size-adjust" => s.rare.size_adjust.map_or("none".into(), |a| {
                let size = a.1.map_or("from-font".into(), number);
                if a.0 == 0 { size } else { format!("{} {size}", font::DIMENSIONS[a.0 as usize]) }
            }),
            "font-stretch" => number(s.font_stretch) + "%",
            "font-variant" => {
                let all: Vec<String> = font::VARIANTS.iter().map(|v| get(v.0)).filter(|v| v != "normal").collect();
                if all.is_empty() { "normal".into() } else { all.join(" ") }
            }
            "font-kerning" => kw(s.rare.kerning, "auto", "none"),
            "font-variant-ligatures" if s.rare.variant_ligatures.as_ref().is_some_and(|l| l.len() > 3 && l.iter().all(|f| f.1 == 0)) => "none".into(),
            "font-variant-ligatures" => variant(&s.rare.variant_ligatures),
            "font-variant-caps" => variant(&s.rare.variant_caps),
            "font-variant-numeric" => variant(&s.rare.variant_numeric),
            "font-variant-east-asian" => variant(&s.rare.variant_east_asian),
            "font-variant-position" => variant(&s.rare.variant_position),
            "font-feature-settings" => list(&s.rare.feature_settings, |f| if f.1 == 1 { quoted(&font::tag_name(f.0)) } else { format!("{} {}", quoted(&font::tag_name(f.0)), f.1) }, "normal"),
            "font-variation-settings" => list(&s.rare.variation_settings, |f| format!("{} {}", quoted(&font::tag_name(f.0)), number(f.1)), "normal"),
            "font-optical-sizing" => kw(s.rare.optical_sizing, "auto", "none"),
            "font-synthesis" => {
                let on: Vec<&str> = ["weight", "style", "small-caps"].into_iter().zip(s.rare.synthesis).filter(|w| w.1).map(|w| w.0).collect();
                if on.is_empty() { "none".into() } else { on.join(" ") }
            }
            "font-synthesis-weight" => kw(s.rare.synthesis[0], "auto", "none"),
            "font-synthesis-style" => kw(s.rare.synthesis[1], "auto", "none"),
            "font-synthesis-small-caps" => kw(s.rare.synthesis[2], "auto", "none"),
            "text-rendering" => kw(s.rare.optimize_speed, "optimizespeed", "auto"),
            "text-wrap-mode" => kw(matches!(s.white_space, WhiteSpace::Nowrap | WhiteSpace::Pre), "nowrap", "wrap"),
            "text-wrap" => match (get("text-wrap-mode"), get("text-wrap-style")) {
                (mode, style) if style == "auto" => mode,
                (mode, style) if mode == "wrap" => style,
                (mode, style) => format!("{mode} {style}"),
            },
            "text-wrap-style" => word(WrapStyle::TABLE, s.rare.wrap_style),
            "text-align-last" => s.rare.align_last.map_or("auto".into(), |a| word(TextAlign::TABLE, a)),
            "text-decoration-skip-ink" => kw(s.rare.skip_ink, "auto", "none"),
            "text-combine-upright" => match s.rare.text_combine {
                0 => "none".into(),
                u8::MAX => "all".into(),
                n => format!("digits {n}"),
            },
            "-webkit-text-fill-color" => color(s.rare.text_fill.unwrap_or(Paint::Current)),
            "-webkit-text-stroke-width" => px(s.rare.text_stroke),
            "-webkit-text-stroke-color" => color(s.rare.text_stroke_color),
            "-webkit-text-stroke" => pair_by(get("-webkit-text-stroke-width"), get("-webkit-text-stroke-color"), " "),
            "transform-box" => word(TransformBox::TABLE, s.rare.transform_box),
            "container-name" => s.rare.container_name.as_ref().map_or("none".into(), |n| join(n, |n| n.to_string(), " ")),
            "content-visibility" => if s.rare.content_visibility == Contain::NONE { "visible" } else if s.rare.content_visibility.skip { "hidden" } else { "auto" }.into(),
            "column-wrap" => s.rare.column_wrap.map_or("auto".into(), |w| kw(w, "wrap", "nowrap")),
            "fill-rule" => kw(s.rare.fill_even_odd, "evenodd", "nonzero"),
            "stroke-linecap" => word(LineCap::TABLE, s.rare.line_cap),
            "stroke-linejoin" => word(LineJoin::TABLE, s.rare.line_join),
            "stroke-miterlimit" => number(s.rare.miter_limit),
            "stroke-dasharray" => list(&s.rare.dashes, len, "none"),
            "stroke-dashoffset" => len(&s.rare.dash_offset),
            "paint-order" => kw(s.rare.stroke_first, "stroke", "normal"),
            "shape-rendering" => kw(s.rare.crisp, "crispedges", "auto"),
            "text-anchor" => word(TextAnchor::TABLE, s.rare.text_anchor),
            "marker-start" => marker(&s.rare.marker_start),
            "marker-mid" => marker(&s.rare.marker_mid),
            "marker-end" => marker(&s.rare.marker_end),
            "counter-reset" => counter(&s.counter_reset),
            "counter-increment" => counter(&s.counter_increment),
            "counter-set" => counter(&s.counter_set),
            "font" => format!("{}{}{} / {} {}", if s.italic { "italic " } else { "" }, if s.font_weight == 400 { String::new() } else { format!("{} ", s.font_weight) }, px(s.font_size), get("line-height"), get("font-family")),
            "line-height" => match s.line_height {
                LineHeight::Normal => "normal".into(),
                LineHeight::Number(n) => px(n * s.font_size),
                LineHeight::Px(v) => px(v),
            },
            "letter-spacing" => if s.letter_spacing == Len::ZERO { "normal".into() } else { len(&s.letter_spacing) },
            "word-spacing" => len(&s.word_spacing),
            "text-align" => word(TextAlign::TABLE, s.text_align),
            "text-transform" => s.text_transform.css(),
            "text-indent" => len(&s.text_indent) + if s.rare.indent_rule.0 { " hanging" } else { "" } + if s.rare.indent_rule.1 { " each-line" } else { "" },
            "text-justify" => word(TextJustify::TABLE, s.rare.justify),
            "text-autospace" => match s.rare.autospace {
                (true, true) => "normal",
                (true, false) => "ideograph-alpha",
                (false, true) => "ideograph-numeric",
                (false, false) => "no-autospace",
            }.into(),
            "hyphens" => word(Hyphens::TABLE, s.rare.hyphens),
            "hyphenate-character" => s.rare.hyphen.as_ref().map_or("auto".into(), |h| quoted(h)),
            "text-shadow" => list(&s.text_shadow, shadow, "none"),
            "white-space" => word(WhiteSpace::TABLE, s.white_space),
            "white-space-collapse" => match s.white_space {
                WhiteSpace::Normal | WhiteSpace::Nowrap => "collapse",
                WhiteSpace::Pre | WhiteSpace::PreWrap => "preserve",
                WhiteSpace::PreLine => "preserve-breaks",
                WhiteSpace::BreakSpaces => "break-spaces",
            }
            .into(),
            "word-break" => word(WordBreak::TABLE, s.word_break),
            "line-break" => word(LineBreak::TABLE, s.rare.line_break),
            "overflow-wrap" | "word-wrap" => word(OverflowWrap::TABLE, s.overflow_wrap),
            "tab-size" => if s.rare.tab_size.1 { px(s.rare.tab_size.0) } else { number(s.rare.tab_size.0) },
            "visibility" => kw(s.visible, "visible", if s.folded { "collapse" } else { "hidden" }),
            "cursor" => word(Cursor::TABLE, s.cursor),
            "pointer-events" => word(Pointing::TABLE, s.pointer_events),
            "user-select" | "-webkit-user-select" => kw(s.selectable, "auto", "none"),
            "image-rendering" => word(Rendering::TABLE, s.rare.rendering),
            "caret-color" => color(s.rare.caret_color),
            "accent-color" => s.accent.map_or("auto".into(), Color::css),
            "appearance" | "-webkit-appearance" => kw(s.native, "auto", "none"),
            "list-style-type" => match &s.rare.numbering {
                Some(Numbering::Text(t)) => quoted(t),
                Some(Numbering::Name(n)) => n.to_string(),
                Some(Numbering::Inline(_)) => return None,
                None => word(ListStyle::TABLE, s.list_style_type),
            },
            "list-style-position" => kw(s.list_inside, "inside", "outside"),
            "list-style-image" => image(&s.rare.list_image),
            "list-style" => format!("{} {} {}", get("list-style-position"), get("list-style-image"), get("list-style-type")),
            "border-collapse" => kw(s.border_collapse, "collapse", "separate"),
            "border-spacing" => pair(px(s.border_spacing.0), px(s.border_spacing.1)),
            "caption-side" => kw(s.caption_bottom, "bottom", "top"),
            "direction" => kw(s.rtl, "rtl", "ltr"),
            "display" if s.rare.item => match s.display {
                Display::Inline => "inline list-item",
                Display::InlineBlock => "inline flow-root list-item",
                Display::FlowRoot => "flow-root list-item",
                _ => "list-item",
            }.into(),
            "display" => word(Display::TABLE, s.display),
            "position" => word(Position::TABLE, s.position),
            "float" => word(Float::TABLE, s.float),
            "clear" => word(Clear::TABLE, s.clear),
            "z-index" => s.z_index.map_or("auto".into(), |z| z.to_string()),
            "overflow" => pair(get("overflow-x"), get("overflow-y")),
            "overflow-x" => word(Overflow::TABLE, s.overflow_x),
            "overflow-y" => word(Overflow::TABLE, s.overflow_y),
            "box-sizing" => kw(s.border_box, "border-box", "content-box"),
            "width" | "inline-size" => size(&s.width, "auto"),
            "height" | "block-size" => size(&s.height, "auto"),
            "min-width" => size(&s.min_width, "auto"),
            "min-height" => size(&s.min_height, "auto"),
            "max-width" => size(&s.max_width, "none"),
            "max-height" => size(&s.max_height, "none"),
            "aspect-ratio" => s.aspect_ratio.map_or("auto".into(), |r| format!("{}{} / {}", if r.auto { "auto " } else { "" }, number(r.size.0), number(r.size.1))),
            "contain-intrinsic-width" => hint(s.rare.contain_width),
            "contain-intrinsic-height" => hint(s.rare.contain_height),
            "contain-intrinsic-size" => pair(get("contain-intrinsic-width"), get("contain-intrinsic-height")),
            "top" => size(&s.top, "auto"),
            "right" => size(&s.right, "auto"),
            "bottom" => size(&s.bottom, "auto"),
            "left" => size(&s.left, "auto"),
            "inset" => four(["top", "right", "bottom", "left"].map(get)),
            "margin" => four(["margin-top", "margin-right", "margin-bottom", "margin-left"].map(get)),
            "margin-top" => size(&s.margin_top, "auto"),
            "margin-right" => size(&s.margin_right, "auto"),
            "margin-bottom" => size(&s.margin_bottom, "auto"),
            "margin-left" => size(&s.margin_left, "auto"),
            "padding" => four(["padding-top", "padding-right", "padding-bottom", "padding-left"].map(get)),
            "padding-top" => len(&s.padding_top),
            "padding-right" => len(&s.padding_right),
            "padding-bottom" => len(&s.padding_bottom),
            "padding-left" => len(&s.padding_left),
            "border-top-width" => width(s.border_top_width, s.border_top_style),
            "border-right-width" => width(s.border_right_width, s.border_right_style),
            "border-bottom-width" => width(s.border_bottom_width, s.border_bottom_style),
            "border-left-width" => width(s.border_left_width, s.border_left_style),
            "border-top-style" => word(BorderStyle::TABLE, s.border_top_style),
            "border-right-style" => word(BorderStyle::TABLE, s.border_right_style),
            "border-bottom-style" => word(BorderStyle::TABLE, s.border_bottom_style),
            "border-left-style" => word(BorderStyle::TABLE, s.border_left_style),
            "border-top-color" => color(s.border_top_color),
            "border-right-color" => color(s.border_right_color),
            "border-bottom-color" => color(s.border_bottom_color),
            "border-left-color" => color(s.border_left_color),
            "border-width" | "border-style" | "border-color" => {
                let tail = &name["border".len()..];
                four(["top", "right", "bottom", "left"].map(|side| get(&format!("border-{side}{tail}"))))
            }
            "border-top" | "border-right" | "border-bottom" | "border-left" => format!("{} {} {}", get(&format!("{name}-width")), get(&format!("{name}-style")), get(&format!("{name}-color"))),
            "border" => {
                let sides = ["border-top", "border-right", "border-bottom", "border-left"].map(get);
                if sides.iter().all(|x| *x == sides[0]) { sides[0].clone() } else { String::new() }
            }
            "mask-border-mode" => kw(s.rare.mask_border_luminance, "luminance", "alpha"),
            _ if name.starts_with("border-image") || name.starts_with("mask-border") => {
                let mask = name.starts_with("mask");
                let (initial, own) = if mask { (BorderImage::mask(), &s.rare.mask_border) } else { (BorderImage::default(), &s.rare.border_image) };
                let v = own.as_deref().unwrap_or(&initial);
                let edge = |e: &EdgeWidth| match e {
                    EdgeWidth::Auto => "auto".into(),
                    EdgeWidth::Times(n) => number(*n),
                    EdgeWidth::Len(l) => len(l),
                };
                // Liczby bez jednostki trzymamy jak piksele.
                let cut = |l: &Len| len(l).trim_end_matches("px").to_string();
                match &name[if mask { "mask-border" } else { "border-image" }.len()..] {
                    "-source" => image(&v.source),
                    "-slice" => four(v.slice.each_ref().map(cut)) + if v.fill { " fill" } else { "" },
                    "-width" => four(v.width.each_ref().map(edge)),
                    "-outset" => four(v.outset.each_ref().map(edge)),
                    "-repeat" => pair(word(Spread::TABLE, v.repeat.0), word(Spread::TABLE, v.repeat.1)),
                    _ => return None,
                }
            }
            "border-top-left-radius" => radius(&s.radius_tl),
            "border-top-right-radius" => radius(&s.radius_tr),
            "border-bottom-right-radius" => radius(&s.radius_br),
            "border-bottom-left-radius" => radius(&s.radius_bl),
            "border-radius" => four([&s.radius_tl, &s.radius_tr, &s.radius_br, &s.radius_bl].map(|r| len(&r.0))),
            "outline-width" => px(s.outline_width),
            "outline-style" => word(BorderStyle::TABLE, s.outline_style),
            "outline-color" => color(s.outline_color),
            "outline-offset" => px(s.outline_offset),
            "outline" => format!("{} {} {}", get("outline-color"), get("outline-style"), get("outline-width")),
            "background-color" => color(s.bg_color),
            "background-image" => list(&s.rare.bg_image, image, "none"),
            "background-position" => list(&s.rare.bg_position, at, "0% 0%"),
            "background-size" => list(&s.rare.bg_size, bg_size, "auto"),
            "background-repeat" => list(&s.rare.bg_repeat, repeat, "repeat"),
            "background-clip" => list(&s.rare.bg_clip, |b| word(BgBox::TABLE, *b), "border-box"),
            "background-origin" => list(&s.rare.bg_origin, |b| word(BgBox::TABLE, *b), "padding-box"),
            "background-attachment" => list(&s.rare.bg_attach, |a| word(Attach::TABLE, *a), "scroll"),
            "background" => format!("{} {} {} {} {} / {} {} {}", get("background-color"), get("background-image"), get("background-repeat"), get("background-attachment"), get("background-position"), get("background-size"), get("background-origin"), get("background-clip")),
            "box-shadow" => list(&s.box_shadow, shadow, "none"),
            "opacity" => number(s.opacity),
            "vertical-align" => match &s.vertical_align {
                VAlign::Baseline => "baseline".into(),
                VAlign::Sub => "sub".into(),
                VAlign::Super => "super".into(),
                VAlign::TextTop => "text-top".into(),
                VAlign::TextBottom => "text-bottom".into(),
                VAlign::Middle => "middle".into(),
                VAlign::Top => "top".into(),
                VAlign::Bottom => "bottom".into(),
                VAlign::Len(l) => len(l),
            },
            "text-decoration-line" => {
                let on = [(decoration::UNDERLINE, "underline"), (decoration::OVERLINE, "overline"), (decoration::LINE_THROUGH, "line-through")];
                let on: Vec<&str> = on.iter().filter(|d| s.decoration_line & d.0 != 0).map(|d| d.1).collect();
                if on.is_empty() { "none".into() } else { on.join(" ") }
            }
            "text-decoration-color" => color(s.decoration_color),
            "text-decoration-style" => word(LineStyle::TABLE, s.decoration_style),
            "text-decoration-thickness" => match s.decoration_thickness {
                Thickness::Auto => "auto".into(),
                Thickness::Font => "from-font".into(),
                Thickness::Px(v) => px(v),
            },
            "text-decoration-inset" => match &s.rare.decoration_inset {
                None => "auto".into(),
                Some((a, b)) if a == b => len(a),
                Some((a, b)) => format!("{} {}", len(a), len(b)),
            },
            "text-underline-offset" => s.rare.underline_offset.map_or("auto".into(), px),
            "text-underline-position" => {
                let (at, right) = s.rare.underline_position;
                let at = match at {
                    UnderlineAt::Auto => "",
                    UnderlineAt::Font => "from-font",
                    UnderlineAt::Under => "under",
                };
                let side = right.map_or("", |r| if r { "right" } else { "left" });
                match (at, side) {
                    ("", "") => "auto".into(),
                    ("", one) | (one, "") => one.into(),
                    _ => format!("{at} {side}"),
                }
            }
            "text-decoration-skip-spaces" => match s.rare.skip_spaces {
                SkipSpaces::All => "all",
                SkipSpaces::Edges(true, true) => "start end",
                SkipSpaces::Edges(true, false) => "start",
                SkipSpaces::Edges(false, true) => "end",
                SkipSpaces::Edges(false, false) => "none",
            }
            .into(),
            "text-decoration" => {
                let mut out = get("text-decoration-line");
                if s.decoration_style != LineStyle::Solid {
                    let _ = write!(out, " {}", get("text-decoration-style"));
                }
                if s.decoration_color != Paint::Current {
                    let _ = write!(out, " {}", color(s.decoration_color));
                }
                out
            }
            "text-emphasis-style" => match &s.rare.emphasis {
                Emphasis::None => "none".into(),
                Emphasis::Text(t) => crate::canon::string(t),
                Emphasis::Shape { open, shape } => match (open, shape.map(|v| word(EmphasisShape::TABLE, v))) {
                    (false, None) => "filled".into(),
                    (true, None) => "open".into(),
                    (false, Some(v)) => v,
                    (true, Some(v)) => format!("open {v}"),
                },
            },
            "text-emphasis-color" => color(s.rare.emphasis_color),
            "text-emphasis" => format!("{} {}", get("text-emphasis-style"), get("text-emphasis-color")),
            "text-emphasis-position" => match s.rare.emphasis_position {
                None => "auto".into(),
                Some((under, false)) => kw(under, "under", "over"),
                Some((under, true)) => kw(under, "under left", "over left"),
            },
            "ruby-position" => kw(s.rare.ruby_under, "under", "over"),
            "text-overflow" => match s.ellipsis.as_deref() {
                None => "clip".into(),
                Some("…") => "ellipsis".into(),
                Some(t) => format!("{t:?}"),
            },
            "white-space-trim" => {
                let on = [("discard-before", 1), ("discard-after", 2), ("discard-inner", 4)].into_iter().filter(|w| s.rare.space_trim & w.1 != 0);
                Some(on.map(|w| w.0).collect::<Vec<_>>().join(" ")).filter(|t| !t.is_empty()).unwrap_or("none".into())
            }
            "text-box-trim" => word(TextTrim::TABLE, s.rare.text_trim),
            "text-box-edge" => match s.rare.text_edge {
                None => "auto".into(),
                Some((a @ (TextEdge::Cap | TextEdge::Ex), TextEdge::Text)) => word(TextEdge::TABLE, a),
                Some((TextEdge::Text, TextEdge::Alphabetic)) => "alphabetic".into(),
                Some((a, b)) if a == b => word(TextEdge::TABLE, a),
                Some((a, b)) => format!("{} {}", word(TextEdge::TABLE, a), word(TextEdge::TABLE, b)),
            },
            "text-box" => match (s.rare.text_trim, s.rare.text_edge) {
                (TextTrim::None, None) => "normal".into(),
                (_, None) => get("text-box-trim"),
                (TextTrim::Both, _) => get("text-box-edge"),
                _ => format!("{} {}", get("text-box-trim"), get("text-box-edge")),
            },
            "max-lines" => match s.rare.max_lines {
                (0, _) => "auto".into(),
                (n, true) => format!("{n} auto"),
                (n, false) => n.to_string(),
            },
            "initial-letter" => match s.rare.initial_letter {
                (0.0, _) => "normal".into(),
                (n, Sink::Auto) => number(n),
                (n, Sink::Drop) => format!("{} drop", number(n)),
                (n, Sink::Raise) => format!("{} raise", number(n)),
                (n, Sink::Lines(l)) => format!("{} {l}", number(n)),
            },
            "continue" => word(Continue::TABLE, s.rare.carry),
            "block-ellipsis" => match s.rare.block_ellipsis.as_deref() {
                None => "no-ellipsis".into(),
                Some("…") => "ellipsis".into(),
                Some(t) => format!("{t:?}"),
            },
            "-webkit-line-clamp" => if s.rare.max_lines.0 == 0 { "none".into() } else { s.rare.max_lines.0.to_string() },
            "-webkit-box-flex" => number(s.rare.box_flex),
            "-webkit-box-orient" => kw(s.rare.box_vertical, "vertical", "horizontal"),
            "line-clamp" => {
                let mut out = Vec::new();
                if s.rare.max_lines.0 > 0 || s.rare.block_ellipsis.as_deref() == Some("…") {
                    out.push(get("max-lines"));
                }
                if s.rare.block_ellipsis.as_deref() != Some("…") {
                    out.push(get("block-ellipsis"));
                }
                if s.rare.carry == Continue::Legacy {
                    out.push("-webkit-legacy".into());
                }
                if s.rare.carry == Continue::Normal { "none".into() } else { out.join(" ") }
            }
            "flex-direction" => word(FlexDirection::TABLE, s.flex_direction),
            "flex-wrap" => word(FlexWrap::TABLE, s.flex_wrap),
            "flex-flow" => brief(get("flex-direction"), get("flex-wrap"), "nowrap"),
            "flex-grow" => number(s.flex_grow),
            "flex-shrink" => number(s.flex_shrink),
            // `flex: 1` daje bazę zero, którą Chrome zapisuje jako procent.
            "flex-basis" if s.flex_basis == Size::Len(Len::ZERO) => "0%".into(),
            "flex-basis" => size(&s.flex_basis, "auto"),
            "flex" => format!("{} {} {}", number(s.flex_grow), number(s.flex_shrink), get("flex-basis")),
            "order" => s.order.to_string(),
            "justify-content" => align(s.justify_content),
            "justify-items" => align(s.justify_items),
            "justify-self" => align(s.justify_self),
            "align-content" => align(s.align_content),
            "align-items" => align(s.align_items),
            "align-self" => align(s.align_self),
            "place-content" => pair(get("align-content"), get("justify-content")),
            "place-items" => pair(get("align-items"), get("justify-items")),
            "place-self" => pair(get("align-self"), get("justify-self")),
            "row-gap" => s.row_gap.as_ref().map_or("normal".into(), len),
            "column-gap" => s.column_gap.as_ref().map_or("normal".into(), len),
            "gap" => pair(get("row-gap"), get("column-gap")),
            "grid-template-columns" => tracks(&s.grid_columns),
            "grid-template-rows" => tracks(&s.grid_rows),
            "grid-template-areas" => s.grid_areas.as_ref().map_or("none".into(), |r| join(r, |r| quoted(&r.join(" ")), " ")),
            "grid-auto-columns" => list(&s.grid_auto_columns, track, "auto"),
            "grid-auto-rows" => list(&s.grid_auto_rows, track, "auto"),
            "grid-auto-flow" => format!("{}{}", kw(s.grid_flow.0, "column", "row"), if s.grid_flow.1 { " dense" } else { "" }),
            "grid-row-start" => line(&s.grid_row_start),
            "grid-row-end" => line(&s.grid_row_end),
            "grid-column-start" => line(&s.grid_column_start),
            "grid-column-end" => line(&s.grid_column_end),
            "grid-row" => lines(&[get("grid-row-start"), get("grid-row-end")]),
            "grid-column" => lines(&[get("grid-column-start"), get("grid-column-end")]),
            "grid-area" => lines(&["grid-row-start", "grid-column-start", "grid-row-end", "grid-column-end"].map(get)),
            "column-count" => s.rare.column_count.map_or("auto".into(), |n| n.to_string()),
            "column-width" => s.rare.column_width.map_or("auto".into(), px),
            "columns" => match (get("column-width"), get("column-count")) {
                (w, n) if w == "auto" => n,
                (w, n) => brief(w, n, "auto"),
            },
            "column-fill" => kw(s.rare.column_fill_auto, "auto", "balance"),
            "column-span" => kw(s.rare.column_span_all, "all", "none"),
            _ if crate::gaps::owns(name) => return crate::gaps::css(&s.rare, name, &color, &len),
            "break-before" => word(Break::TABLE, s.rare.break_before),
            "break-after" => word(Break::TABLE, s.rare.break_after),
            "break-inside" => word(Break::TABLE, s.rare.break_inside),
            "orphans" => s.rare.orphans.to_string(),
            "widows" => s.rare.widows.to_string(),
            "table-layout" => kw(s.table_fixed, "fixed", "auto"),
            "transform" => match s.transform.as_deref() {
                None => "none".into(),
                Some(t) => matrix(t),
            },
            "translate" | "rotate" | "scale" => match if name == "translate" { &s.translate } else if name == "rotate" { &s.rotate } else { &s.scale } {
                Some(Transform::Translate(x, Len::ZERO, 0.0)) => len(x),
                Some(Transform::Translate(x, y, 0.0)) => format!("{} {}", len(x), len(y)),
                Some(Transform::Translate(x, y, z)) => format!("{} {} {}", len(x), len(y), px(*z)),
                Some(Transform::Rotate(axis, a)) => {
                    let axis = match *axis {
                        [0.0, 0.0, 1.0] => String::new(),
                        [1.0, 0.0, 0.0] => "x ".into(),
                        [0.0, 1.0, 0.0] => "y ".into(),
                        a => join(&a, |v| number(*v), " ") + " ",
                    };
                    format!("{axis}{}deg", number(*a))
                }
                Some(Transform::Scale([x, y, 1.0])) => pair(number(*x), number(*y)),
                Some(Transform::Scale(v)) => join(v, |v| number(*v), " "),
                _ => "none".into(),
            },
            "transform-origin" => s.transform_origin.as_ref().map_or("50% 50%".into(), |(x, y, z)| if *z == 0.0 { format!("{} {}", len(x), len(y)) } else { format!("{} {} {}", len(x), len(y), px(*z)) }),
            "object-fit" => word(ObjectFit::TABLE, s.object_fit),
            "object-position" => at(&s.object_position),
            "content" => match s.content.as_deref() {
                None => "normal".into(),
                Some(c) => join(c, |c| if let Content::Text(t) = c { quoted(t) } else { "none".into() }, " "),
            },
            "fill" | "stroke" => match if name == "fill" { &s.rare.fill } else { &s.rare.stroke } {
                Fill::None => "none".into(),
                Fill::Paint(p) => color(*p),
                Fill::Url(u, _) => format!("url(\"#{u}\")"),
            },
            "fill-opacity" => number(s.rare.fill_opacity),
            "stroke-opacity" => number(s.rare.stroke_opacity),
            "stop-color" => color(s.rare.stop_color),
            "stop-opacity" => number(s.rare.stop_opacity),
            // Bez wartości w arkuszu liczy się atrybut, o którym styl nic nie wie.
            "x" => len(s.rare.svg_x.as_ref()?),
            "y" => len(s.rare.svg_y.as_ref()?),
            "cx" => len(s.rare.svg_cx.as_ref()?),
            "cy" => len(s.rare.svg_cy.as_ref()?),
            "r" => len(s.rare.svg_r.as_ref()?),
            "rx" => s.rare.svg_rx.as_ref().map_or("auto".into(), len),
            "ry" => s.rare.svg_ry.as_ref().map_or("auto".into(), len),
            "flood-color" => color(s.rare.flood_color),
            "flood-opacity" => number(s.rare.flood_opacity),
            "lighting-color" => color(s.rare.lighting_color),
            "color-interpolation-filters" => kw(s.rare.filter_linear, "linearrgb", "srgb"),
            "stroke-width" => len(&s.rare.stroke_width),
            "resize" => "none".into(),
            n if n.starts_with("transition") || n.starts_with("animation") => return s.rare.moves.as_ref().map_or_else(|| Moves::default().css(n), |m| m.css(n)),
            // Rysunki pamiętamy w postaci gotowej do rysowania, z której nie da się odtworzyć zapisu.
            "filter" | "backdrop-filter" => match if name == "filter" { &s.rare.filter } else { &s.rare.backdrop } {
                None => "none".into(),
                Some(l) => join(l, |f| match f {
                    Filter::Tint(Tint::HueRotate, a) => format!("hue-rotate({}deg)", number(*a)),
                    Filter::Tint(t, v) => format!("{}({})", word(Tint::TABLE, *t), number(*v)),
                    Filter::Blur(v) => format!("blur({})", px(*v)),
                    Filter::Shadow(w) => format!("drop-shadow({})", shadow(w)),
                    Filter::Url(u) => format!("url(\"{u}\")"),
                }, " "),
            },
            "offset-path" => s.rare.offset_path.as_ref().map_or("none".into(), |p| p.css()),
            "offset-distance" => len(&s.rare.offset_distance),
            "offset-rotate" => s.rare.offset_rotate.css(),
            "offset-anchor" => s.rare.offset_anchor.as_ref().map_or("auto".into(), at),
            "offset-position" => match &s.rare.offset_position {
                None => "normal".into(),
                Some(None) => "auto".into(),
                Some(Some(p)) => at(p),
            },
            "offset" => {
                let r = &s.rare;
                let mut out: Vec<String> = Vec::new();
                if r.offset_position.is_some() || r.offset_path.is_none() {
                    out.push(get("offset-position"));
                }
                if r.offset_path.is_some() {
                    out.push(get("offset-path"));
                    if r.offset_distance != Len::ZERO {
                        out.push(get("offset-distance"));
                    }
                    if get("offset-rotate") != "auto" {
                        out.push(get("offset-rotate"));
                    }
                }
                if r.offset_anchor.is_some() {
                    out.push(format!("/ {}", get("offset-anchor")));
                }
                out.join(" ")
            }
            "object-view-box" => s.rare.view_box.as_ref().map_or("none".into(), |v| format!("inset({})", four(v.each_ref().map(len)))),
            "clip-path" => match s.rare.clip_path.as_deref() {
                None => "none".into(),
                Some(ClipPath::Url(id)) => format!("url(\"#{id}\")"),
                Some(ClipPath::Shape(f, b)) => shape(f, (*b != RefBox::Border).then_some(word(RefBox::TABLE, *b)), "border-box"),
            },
            "shape-outside" => match s.rare.shape_outside.as_deref() {
                None => "none".into(),
                Some(Outside::Image(i)) => image(i),
                Some(Outside::Shape(f, b)) => shape(f, b.map(|b| word(BgBox::TABLE, b)), "margin-box"),
            },
            "scroll-margin" => four(["scroll-margin-top", "scroll-margin-right", "scroll-margin-bottom", "scroll-margin-left"].map(get)),
            "scroll-margin-top" => px(s.rare.scroll_margin_top),
            "scroll-margin-right" => px(s.rare.scroll_margin_right),
            "scroll-margin-bottom" => px(s.rare.scroll_margin_bottom),
            "scroll-margin-left" => px(s.rare.scroll_margin_left),
            "scroll-padding" => four(["scroll-padding-top", "scroll-padding-right", "scroll-padding-bottom", "scroll-padding-left"].map(get)),
            "scroll-padding-top" => size(&s.rare.scroll_padding_top, "auto"),
            "scroll-padding-right" => size(&s.rare.scroll_padding_right, "auto"),
            "scroll-padding-bottom" => size(&s.rare.scroll_padding_bottom, "auto"),
            "scroll-padding-left" => size(&s.rare.scroll_padding_left, "auto"),
            "scrollbar-width" => if s.rare.scrollbar_none { "none" } else { "auto" }.into(),
            "anchor-name" => list(&s.rare.anchor_name, |n| n.to_string(), "none"),
            "anchor-scope" => match s.rare.anchor_scope.as_deref() {
                None => "none".into(),
                Some(Reach::All) => "all".into(),
                Some(Reach::Names(n)) => join(n, |n| n.to_string(), ", "),
            },
            "position-anchor" => match &s.rare.position_anchor {
                Target::Normal => "normal".into(),
                Target::None => "none".into(),
                Target::Auto => "auto".into(),
                Target::Name(n) => n.to_string(),
            },
            "position-area" => s.rare.position_area.map_or("none".into(), |a| area(&a)),
            "position-try-order" => order(s.rare.try_order).into(),
            "position-try-fallbacks" => list(&s.rare.try_fallbacks, fallback, "none"),
            "position-try" => {
                let (order, list) = (order(s.rare.try_order), get("position-try-fallbacks"));
                if order == "normal" { list } else { format!("{order} {list}") }
            }
            "position-visibility" => {
                let v = s.rare.position_visibility;
                let words: Vec<&str> = [(v.anchor_valid, "anchors-valid"), (v.anchor_visible, "anchors-visible"), (v.no_overflow, "no-overflow")].iter().filter(|w| w.0).map(|w| w.1).collect();
                if words.is_empty() { "always".into() } else { words.join(" ") }
            }
            "overflow-clip-margin" => match s.rare.clip_margin {
                (BgBox::Padding, by) => px(by),
                (b, 0.0) => word(BgBox::TABLE, b),
                (b, by) => format!("{} {}", word(BgBox::TABLE, b), px(by)),
            },
            "shape-margin" => len(&s.rare.shape_margin),
            "shape-image-threshold" => number(s.rare.shape_threshold),
            "contain" if !s.rare.contain.any => "none".into(),
            "will-change" if s.rare.will == ((false, false), false) => "auto".into(),
            "clip" => s.clip.map_or("auto".into(), |c| format!("rect({})", join(&c, |v| v.map_or("auto".into(), px), ", "))),
            "perspective" => s.rare.perspective.map_or("none".into(), px),
            "perspective-origin" => at(&s.rare.perspective_origin),
            "transform-style" => kw(s.rare.preserve, "preserve-3d", "flat"),
            "backface-visibility" => kw(s.rare.hide_back, "hidden", "visible"),
            "mask-image" | "-webkit-mask-image" => list(&s.rare.mask_image, image, "none"),
            "mask-position" => list(&s.rare.mask_position, at, "0% 0%"),
            "mask-size" => list(&s.rare.mask_size, bg_size, "auto"),
            "mask-repeat" => list(&s.rare.mask_repeat, repeat, "repeat"),
            "mask-clip" => list(&s.rare.mask_clip, |b| b.map_or("no-clip".into(), |b| word(RefBox::TABLE, b)), "border-box"),
            "mask-origin" => list(&s.rare.mask_origin, |b| word(RefBox::TABLE, *b), "border-box"),
            "mask-composite" => list(&s.rare.mask_composite, |c| word(Composite::TABLE, *c), "add"),
            "mask-mode" => list(&s.rare.mask_mode, |m| m.map_or("match-source".into(), |l| kw(l, "luminance", "alpha")), "match-source"),
            "mask-type" => kw(s.rare.mask_alpha, "alpha", "luminance"),
            "clip-rule" => kw(s.rare.clip_even_odd, "evenodd", "nonzero"),
            "box-decoration-break" | "-webkit-box-decoration-break" => kw(s.rare.decoration_clone, "clone", "slice"),
            "column-height" => s.rare.column_height.map_or("auto".into(), px),
            "background-blend-mode" => list(&s.rare.bg_blend, |b| word(Blend::TABLE, *b), "normal"),
            "zoom" => number(s.rare.zoom),
            "writing-mode" => word(WritingMode::TABLE, s.writing_mode),
            "text-orientation" => word(TextOrientation::TABLE, s.rare.text_orientation),
            "unicode-bidi" => word(UnicodeBidi::TABLE, s.rare.unicode_bidi),
            "container-type" => word(ContainerType::TABLE, s.rare.container_type),
            "mix-blend-mode" => word(Blend::TABLE, s.rare.blend),
            "isolation" => kw(s.rare.isolate, "isolate", "auto"),
            "scroll-behavior" | "touch-action" | "overscroll-behavior" => "auto".into(),
            "color-scheme" => kw(s.dark, "dark", "normal"),
            n if ALIASES.iter().any(|a| a.0 == n) => return self.css(ALIASES.iter().find(|a| a.0 == n)?.1),
            n if n.starts_with("-webkit-") => return self.css(&n[8..]),
            _ => return self.var(name).map(|v| v.trim().to_owned()),
        })
    }
}

fn area(a: &Area) -> String {
    let word = |z: &Zone, named: bool| {
        if z.bands == (0, 2) {
            return "span-all".into();
        }
        if z.bands == (1, 1) {
            return "center".to_owned();
        }
        let (span, end) = (z.bands.0 != z.bands.1, z.bands.1 == 2);
        let span = if span { "span-" } else { "" };
        if !z.flow {
            return format!("{span}{}", match (z.axis, end) {
                (Axis::X, false) => "left",
                (Axis::X, true) => "right",
                (_, false) => "top",
                (_, true) => "bottom",
            });
        }
        let axis = match z.axis {
            _ if !named => "",
            Axis::X => "x-",
            Axis::Y => "y-",
            Axis::Inline => "inline-",
            Axis::Block => "block-",
        };
        format!("{span}{}{axis}{}", if z.own { "self-" } else { "" }, if end { "end" } else { "start" })
    };
    // Kolejność: najpierw oś pozioma albo w poprzek wierszy.
    let [a, b] = if matches!(a[0].axis, Axis::Y | Axis::Inline) { [a[1], a[0]] } else { *a };
    let plain = |z: &Zone| !z.flow || z.bands == (0, 2) || z.bands == (1, 1);
    let named = matches!(a.axis, Axis::X) || plain(&a) != plain(&b) || a.bands == (0, 2) || b.bands == (0, 2);
    let (x, y) = (word(&a, named), word(&b, named));
    if y == "span-all" && !plain(&a) || y == "span-all" && !a.flow && x != "span-all" && x != "center" || x == y && matches!(a.axis, Axis::Block) {
        x
    } else if x == "span-all" && y != "center" {
        y
    } else {
        format!("{x} {y}")
    }
}

fn order(o: Order) -> &'static str {
    match o {
        Order::Normal => "normal",
        Order::Width => "most-width",
        Order::Height => "most-height",
        Order::Inline => "most-inline-size",
        Order::Block => "most-block-size",
    }
}

fn fallback(t: &Try) -> String {
    match t {
        Try::Area(a) => area(a),
        Try::Rule(name, tactics) => {
            let word = |t: &Tactic| match t {
                Tactic::Block => "flip-block",
                Tactic::Inline => "flip-inline",
                Tactic::X => "flip-x",
                Tactic::Y => "flip-y",
                Tactic::Start => "flip-start",
            };
            name.as_deref().into_iter().chain(tactics.iter().map(word)).collect::<Vec<_>>().join(" ")
        }
    }
}

/// Figura i pudełko. Domyślnego pudełka obok figury się nie pisze.
fn shape(f: &Option<Figure>, area: Option<String>, initial: &str) -> String {
    match (f, area) {
        (Some(f), Some(b)) => format!("{} {b}", figure(f)),
        (Some(f), None) => figure(f),
        (None, b) => b.unwrap_or(initial.into()),
    }
}

pub(crate) fn figure(f: &Figure) -> String {
    let rule = |even_odd: bool| if even_odd { "evenodd, " } else { "" };
    match f {
        Figure::Inset(sides, radii) => {
            let sides = four(sides.each_ref().map(len));
            let round = pair_by(four(radii.each_ref().map(|r| len(&r.0))), four(radii.each_ref().map(|r| len(&r.1))), " / ");
            if round == "0px" { format!("inset({sides})") } else { format!("inset({sides} round {round})") }
        }
        Figure::Ellipse { circle, rx, ry, at } => {
            let one = |r: &Radius| match r {
                Radius::Closest => "closest-side".into(),
                Radius::Farthest => "farthest-side".into(),
                Radius::Len(l) => len(l),
            };
            let place = format!("at {} {}", len(&at.0), len(&at.1));
            let sizes = match (circle, rx, ry) {
                (true, Radius::Closest, _) | (false, Radius::Closest, Radius::Closest) => String::new(),
                (true, r, _) => one(r) + " ",
                (false, x, y) => format!("{} {} ", one(x), one(y)),
            };
            format!("{}({sizes}{place})", if *circle { "circle" } else { "ellipse" })
        }
        Figure::Polygon { even_odd, points } => format!("polygon({}{})", rule(*even_odd), join(points, |p| format!("{} {}", len(&p.0), len(&p.1)), ", ")),
        Figure::Path { css, even_odd, steps } => crate::figure::css(steps, *css, *even_odd),
    }
}

fn bg_size(b: &BgSize) -> String {
    match b {
        BgSize::Cover => "cover".into(),
        BgSize::Contain => "contain".into(),
        BgSize::Size(a, b) => pair(size(a, "auto"), size(b, "auto")),
    }
}

fn repeat(r: &(Repeat, Repeat)) -> String {
    match r {
        (Repeat::Repeat, Repeat::No) => "repeat-x".into(),
        (Repeat::No, Repeat::Repeat) => "repeat-y".into(),
        (x, y) => pair(word(Repeat::TABLE, *x), word(Repeat::TABLE, *y)),
    }
}

fn gradient(g: &Gradient, color: &dyn Fn(Paint) -> String) -> String {
    let head = match &g.kind {
        GradientKind::Linear(180.0) => String::new(),
        GradientKind::Linear(a) => format!("{}deg, ", number(*a)),
        GradientKind::Corner(x, y) => format!("to {} {}, ", if *y < 0.0 { "top" } else { "bottom" }, if *x < 0.0 { "left" } else { "right" }),
        GradientKind::Radial { circle, at, .. } => format!("{}at {} {}, ", if *circle { "circle " } else { "" }, len(&at.0), len(&at.1)),
        GradientKind::Conic { from, at } => format!("from {}deg at {} {}, ", number(*from), len(&at.0), len(&at.1)),
    };
    let kind = match &g.kind {
        GradientKind::Linear(_) | GradientKind::Corner(..) => "linear",
        GradientKind::Radial { .. } => "radial",
        GradientKind::Conic { .. } => "conic",
    };
    let stops = join(&g.stops, |(c, p)| c.iter().map(|c| color(*c)).chain(p.iter().map(len)).collect::<Vec<_>>().join(" "), ", ");
    format!("{}{kind}-gradient({head}{stops})", if g.repeating { "repeating-" } else { "" })
}

/// Złożenie przekształceń. Procenty liczą się od zera, bo rozmiaru pudełka tu nie znamy.
pub(crate) fn matrix(list: &[Transform]) -> String {
    let m = space::all(list, 0.0, 0.0);
    let write = |m: &[f32]| join(m, |v| number(if v.abs() < 1e-6 { 0.0 } else { *v }), ", ");
    let plane = [m[0], m[1], m[4], m[5], m[12], m[13]];
    if !list.iter().any(Transform::deep) { format!("matrix({})", write(&plane)) } else { format!("matrix3d({})", write(&m)) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Units, style};

    #[test]
    fn wartosci_wracaja_jako_tekst() {
        let parent = Style::default();
        let cx = Context { units: Units::new(16.0), parent: &parent, step: None };
        for (name, value, want) in [
            ("color", "#ff000080", "rgba(255, 0, 0, 0.5)"),
            ("background-color", "Red", "rgb(255, 0, 0)"),
            ("text-wrap", "pretty", "pretty"),
            ("text-wrap", "nowrap balance", "nowrap balance"),
            ("text-wrap", "wrap", "wrap"),
            ("margin", "1px 2em", "1px 32px"),
            ("padding", "1px 2px 3px 4px", "1px 2px 3px 4px"),
            ("width", "calc(100% - 20px)", "calc(100% - 20px)"),
            ("display", "INLINE-block", "inline-block"),
            ("opacity", "0.35", "0.35"),
            ("border-block-end-width", "4px", "0px"),
            ("inset-inline-start", "4px", "4px"),
            ("border-image-slice", "10 20% fill", "10 20% fill"),
            ("transform", "translate(10px, 5px) scale(2)", "matrix(2, 0, 0, 2, 10, 5)"),
            ("grid-template-columns", "1fr minmax(10px, 2fr)", "1fr minmax(10px, 2fr)"),
            ("box-shadow", "1px 2px 3px red", "rgb(255, 0, 0) 1px 2px 3px 0px"),
            ("flex", "1", "1 1 0%"),
            ("transform", "translateZ(5px)", "matrix3d(1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 5, 1)"),
            ("grid-template-rows", "[a] 10px repeat(auto-fit, 20px)", "[a] 10px repeat(auto-fit, 20px)"),
            ("justify-content", "safe center", "safe center"),
            ("list-style-type", "upper-roman", "upper-roman"),
            ("background-repeat", "repeat no-repeat, space", "repeat-x, space"),
        ] {
            let mut s = Style::default();
            style::apply(&mut s, name, value, &cx).unwrap();
            assert_eq!(s.css(name).as_deref(), Some(want), "{name}");
        }
        // The image may come later than the rest of the background.
        let mut s = Style::default();
        for (name, value) in [("background", "none no-repeat center"), ("background-image", "url(a.png)")] {
            style::apply(&mut s, name, value, &cx).unwrap();
        }
        assert_eq!((s.css("background-repeat"), s.css("background-position")), (Some("no-repeat".into()), Some("50% 50%".into())));
        assert_eq!((number(1.0 / 3.0), number(1234.5678), number(-0.1)), ("0.333333".into(), "1234.57".into(), "-0.1".into()));
    }
}
