//! Układanie wierszy: łamanie tekstu, wyrównanie do linii bazowej i elementy śródliniowe.

use crate::{
    bidi,
    block::{FloatRow, Floats, Layout},
    breaks,
    tree::{Edges, Id, Kind, Widget, collapses},
};
use rf_css::{
    FontUnits, Style,
    style::{Clear, Display, Emphasis, LineBreak, LineHeight, OverflowWrap, TextAlign, TextOrientation, TextTransform, UnicodeBidi, VAlign, WhiteSpace, WordBreak, WrapStyle, WritingMode},
};
use rf_dom::Quirks;
use rf_text::{Face, Fonts, Glyph, Metrics, Run, Spec, Stance};
use std::{borrow::Cow, collections::HashMap, rc::Rc};

/// Znak, na którym wolno podzielić wyraz.
const SOFT_HYPHEN: char = '\u{AD}';

pub struct Line {
    pub y: f32,
    pub h: f32,
    /// Odległość linii bazowej kontenera od góry wiersza.
    pub base: f32,
    pub frags: Vec<Frag>,
}

impl std::fmt::Debug for Line {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Line(y={}, h={}, {} części)", self.y, self.h, self.frags.len())
    }
}

impl Line {
    /// Linia bazowa w układzie kontenera. Wiersz bez treści jej nie ma.
    pub(crate) fn baseline(&self) -> Option<f32> {
        (!self.frags.is_empty()).then_some(self.y + self.base)
    }

    /// Przesuwa wiersz razem z elementami, które w nim stoją.
    pub(crate) fn shift(&mut self, boxes: &mut [crate::tree::Box], dx: f32, dy: f32) {
        self.y += dy;
        for f in &mut self.frags {
            match f {
                Frag::Text { x, y, .. } | Frag::Box { x, y, .. } => (*x, *y) = (*x + dx, *y + dy),
                Frag::Atomic(a) => {
                    let a = &mut boxes[*a];
                    (a.x, a.y) = (a.x + dx, a.y + dy);
                }
            }
        }
    }
}

/// Część wiersza. Współrzędne względem kontenera, na końcu względem strony.
#[derive(Clone)]
pub enum Frag {
    /// Glify z początkiem w `x` na linii bazowej `y`. `owner` to pudełko tekstu.
    Text { owner: Id, x: f32, y: f32, w: f32, runs: Vec<Run> },
    /// Tło i obramowanie elementu śródliniowego.
    Box { owner: Id, x: f32, y: f32, w: f32, h: f32, first: bool, last: bool },
    /// Element z własnym układem, np. `inline-block`. Położenie jest w samym pudełku.
    Atomic(Id),
}

/// Najmniejsza jednostka układania: tekst między miejscami łamania albo zdarzenie.
#[derive(Clone)]
enum Piece {
    /// `hyphen` to szerokość łącznika, który pojawia się, gdy wiersz kończy się na miękkim łączniku.
    Text { owner: Id, text: Slice, w: f32, space: f32, hyphen: f32 },
    Open(Id),
    Close(Id),
    Atomic(Id),
    Float(Id),
    Absolute(Id),
    /// Twardy koniec wiersza i strona, z której następny omija elementy pływające.
    Break(Clear),
}

/// Kolejne glify ze wspólnej listy całego pudełka tekstu. Dzięki temu słowa nie mają własnych kopii.
#[derive(Clone)]
struct Slice {
    runs: Rc<Vec<Run>>,
    first: u32,
    count: u32,
}

impl From<Vec<Run>> for Slice {
    fn from(runs: Vec<Run>) -> Slice {
        let count = runs.iter().map(|r| r.glyphs.len() as u32).sum();
        Slice { runs: Rc::new(runs), first: 0, count }
    }
}

impl Slice {
    fn parts(&self) -> impl Iterator<Item = (&Rc<Face>, &[Glyph])> {
        let (mut skip, mut left) = (self.first as usize, self.count as usize);
        self.runs.iter().filter_map(move |r| {
            let from = skip.min(r.glyphs.len());
            let to = (from + left).min(r.glyphs.len());
            (skip, left) = (skip - from, left - (to - from));
            (to > from).then(|| (&r.face, &r.glyphs[from..to]))
        })
    }

    fn glyphs(&self) -> impl Iterator<Item = &Glyph> {
        self.parts().flat_map(|p| p.1)
    }

    /// Położenie początku na wspólnej liście.
    fn origin(&self) -> f32 {
        self.glyphs().next().map_or(0.0, |g| g.x)
    }

    fn width(&self) -> f32 {
        self.glyphs().map(|g| g.advance).sum()
    }

    /// Klastry pierwszego i ostatniego glifu.
    fn ends(&self) -> Option<(u32, u32)> {
        Some((self.glyphs().next()?.cluster, self.glyphs().last()?.cluster))
    }

    /// Dzieli za długie słowo. `force` gwarantuje co najmniej jeden znak, żeby układ zawsze szedł naprzód.
    fn split(&self, width: f32, force: bool, rtl: bool) -> Option<(Slice, Slice)> {
        let mut glyphs: Vec<_> = self.glyphs().collect();
        if rtl {
            // Pierwsze litery leżą na końcu listy.
            glyphs.reverse();
        }
        let mut used = 0.0;
        let mut cut = glyphs.iter().position(|g| {
            used += g.advance;
            used > width
        })?;
        cut = cut.max(force as usize);
        while cut < glyphs.len() && cut > 0 && glyphs[cut].cluster == glyphs[cut - 1].cluster {
            cut += 1;
        }
        if cut == 0 || cut >= glyphs.len() {
            return None;
        }
        let part = |from: u32, to: u32| Slice { first: self.first + from, count: to - from, ..self.clone() };
        let (at, all) = (cut as u32, self.count);
        Some(if rtl { (part(all - at, all), part(0, all - at)) } else { (part(0, at), part(at, all)) })
    }
}

#[derive(Clone)]
pub struct Pieces {
    list: Vec<Piece>,
    /// Czy przed kawałkiem o tym numerze wolno złamać wiersz.
    breaks: Vec<bool>,
    /// Poziomy kawałków w tekście dwukierunkowym. Dla zwykłego tekstu lista jest pusta.
    levels: Vec<u8>,
    /// Kierunek kolejnych akapitów. Więcej niż jeden jest tylko dla `unicode-bidi: plaintext`.
    rtl: Vec<bool>,
    /// Czy w tekście są zachowane tabulatory. Ich szerokość zależy od miejsca w wierszu.
    tabs: bool,
    /// Czy są tu ruby albo znaki wyróżnienia, które mogą rozsunąć wiersze.
    noted: bool,
}

impl Pieces {
    fn part(&self, r: std::ops::Range<usize>) -> Pieces {
        let levels = if self.levels.is_empty() { Vec::new() } else { self.levels[r.clone()].to_vec() };
        Pieces { list: self.list[r.clone()].to_vec(), breaks: self.breaks[r].to_vec(), levels, rtl: self.rtl.clone(), ..*self }
    }
}

pub fn spec(s: &Style) -> Spec<'_> {
    Spec {
        families: s.font_family.as_deref().unwrap_or_default(),
        size: s.font_size,
        weight: s.font_weight,
        italic: s.italic,
        lang: s.locale.as_deref().unwrap_or_default(),
        stretch: s.font_stretch,
        features: s.font_features.as_deref().unwrap_or_default(),
        variations: s.rare.variation_settings.as_deref().unwrap_or_default(),
        caps: s.rare.variant_caps.as_deref().unwrap_or_default(),
        optical: s.rare.optical_sizing,
        palettes: s.font_palettes.as_deref().unwrap_or_default(),
        adjust: s.rare.size_adjust.map(|a| (a.0, a.1)),
        synthesis: s.rare.synthesis,
        // Kierunek każdego odcinka ustala dopiero algorytm bidi.
        rtl: false,
        stance: match (s.writing_mode, s.rare.text_orientation) {
            (WritingMode::VerticalRl | WritingMode::VerticalLr, TextOrientation::Mixed) => Stance::Mixed,
            (WritingMode::VerticalRl | WritingMode::VerticalLr, TextOrientation::Upright) => Stance::Upright,
            _ => Stance::Along,
        },
    }
}

/// Wymiary, na których CSS opiera jednostki `ex`, `ch`, `cap`, `ic` i `lh`. Zastępcze proporcje są takie jak w Chromium.
pub fn font_units(fonts: &Fonts, s: &Style) -> FontUnits {
    let (spec, em) = (spec(s), s.font_size);
    let m = fonts.metrics(&spec);
    FontUnits {
        ex: if m.x_height > 0.0 { m.x_height } else { m.ascent * 0.56 },
        ch: fonts.advance('0', &spec).unwrap_or(em * 0.5),
        cap: if m.cap_height > 0.0 { m.cap_height } else { m.ascent },
        ic: fonts.advance('水', &spec).unwrap_or(em),
        lh: s.line_height_px(m.line_height()),
    }
}

/// Ile tekst o wysokości wiersza `lh` sięga nad i pod linię bazową.
fn leading(lh: f32, m: &Metrics) -> (f32, f32) {
    // Jak w Chrome: górna połowa w dół do pełnego piksela, żeby linia bazowa nie wypadała między pikselami.
    // Iloczyn 1.10714285 × 28 to 31, a nie odrobinę mniej.
    let lh = (lh * 64.0).round() / 64.0;
    let above = ((lh - m.ascent - m.descent) / 2.0).floor();
    (m.ascent + above, lh - m.ascent - above)
}

fn wraps(w: WhiteSpace) -> bool {
    !matches!(w, WhiteSpace::Nowrap | WhiteSpace::Pre)
}

/// Fragment tekstu kontenera należący do jednego pudełka.
struct Item {
    owner: Id,
    range: std::ops::Range<usize>,
    /// Czy wolno złamać wiersz przed tym fragmentem.
    wrap: bool,
}

impl Layout<'_> {
    /// Dzieli zawartość kontenera na kawałki. Wynik nie zależy od szerokości.
    /// W pudełkach zostaje tekst taki, jaki widać, bo do niego odnoszą się numery klastrów w glifach.
    fn pieces(&mut self, id: Id) -> Pieces {
        enum Ev {
            Item(Item),
            /// Kawałek, zgoda na złamanie przed nim i znaki, które ma w tekście.
            Piece(Piece, bool, &'static str),
        }
        let mut text = String::new();
        let mut events: Vec<Ev> = Vec::new();
        // Czy trzeba szukać fragmentów o różnych kierunkach.
        let container = &self.tree.boxes[id].style;
        let (rtl, plain) = (container.rtl, container.rare.unicode_bidi == UnicodeBidi::Plaintext);
        if container.rare.unicode_bidi == UnicodeBidi::Override || container.rare.unicode_bidi == UnicodeBidi::IsolateOverride {
            text.push(if rtl { '\u{202E}' } else { '\u{202D}' });
        }
        let lead = text.len();
        // Spacja na początku wiersza i po innej spacji znika.
        let mut after_space = true;
        let mut noted = false;
        // O łamaniu między dwoma znakami decyduje `white-space` ich najbliższego wspólnego przodka.
        let mut ancestors = vec![wraps(self.tree.boxes[id].style.white_space)];
        let mut common = 0;
        let mut stack: Vec<(Id, bool)> = self.tree.boxes[id].children.iter().rev().map(|&c| (c, false)).collect();
        while let Some((c, closing)) = stack.pop() {
            let b = &self.tree.boxes[c];
            if closing {
                ancestors.pop();
                common = common.min(ancestors.len() - 1);
                events.push(Ev::Piece(Piece::Close(c), false, controls(&b.style).1));
                text.push_str(controls(&b.style).1);
                continue;
            }
            if self.tree.is_out_of_flow(c) {
                events.push(Ev::Piece(Piece::Absolute(c), false, ""));
                continue;
            }
            if self.tree.is_float(c) {
                events.push(Ev::Piece(Piece::Float(c), false, ""));
                continue;
            }
            match &b.kind {
                Kind::Text(t) => {
                    let start = text.len();
                    self.collect_text(t, &b.style, &mut text, &mut after_space);
                    if text.len() > start {
                        noted |= b.style.rare.emphasis != Emphasis::None;
                        events.push(Ev::Item(Item { owner: c, range: start..text.len(), wrap: ancestors[common] }));
                        common = ancestors.len() - 1;
                    }
                }
                Kind::Break => {
                    text.push('\n');
                    after_space = true;
                    events.push(Ev::Piece(Piece::Break(b.style.clear), false, "\n"));
                }
                Kind::Inline => {
                    events.push(Ev::Piece(Piece::Open(c), false, controls(&b.style).0));
                    text.push_str(controls(&b.style).0);
                    ancestors.push(wraps(b.style.white_space));
                    stack.push((c, true));
                    stack.extend(b.children.iter().rev().map(|&k| (k, false)));
                }
                _ => {
                    text.push('\u{FFFC}');
                    after_space = false;
                    noted |= b.kind == Kind::Ruby;
                    events.push(Ev::Piece(Piece::Atomic(c), ancestors[common], "\u{FFFC}"));
                    common = ancestors.len() - 1;
                }
            }
        }
        // Miejsca łamania liczymy dla całego tekstu, bo słowo może przechodzić przez `<b>`.
        let parts: Vec<_> = events.iter().filter_map(|e| if let Ev::Item(i) = e { Some((i.range.clone(), &*self.tree.boxes[i.owner].style)) } else { None }).collect();
        let mut allowed = breaks::allowed(&text, &parts);
        let mut levels = Vec::new();
        let mut rights = vec![rtl];
        // Znaki stojące prosto idą zawsze po kolei.
        let upright = spec(&self.tree.boxes[id].style).stance == Stance::Upright;
        // Krawędzie elementu, który biegnie od prawej, zamieniają się stronami także w tekście bez liter od prawej.
        let opposed = |e: &Ev| matches!(e, Ev::Piece(Piece::Open(b), ..) if self.tree.boxes[*b].style.rtl);
        if !upright && (rtl || lead > 0 || bidi::needed(&text) || events.iter().any(opposed)) {
            // Kierunek z CSS obowiązuje także za wymuszonym złamaniem wiersza, więc otwieramy go tam na nowo.
            // Znaki sterujące z treści strony kończą się razem z akapitem.
            let (mut full, mut kept) = (text[..lead].to_string(), vec![true; text[..lead].chars().count()]);
            let mut open = vec![&text[..lead]];
            for ev in &events {
                let part = match ev {
                    Ev::Item(i) => &text[i.range.clone()],
                    Ev::Piece(_, _, s) => s,
                };
                for c in part.chars() {
                    full.push(c);
                    kept.push(true);
                    if c == '\n' {
                        open.iter().for_each(|o| full.push_str(o));
                        kept.resize(kept.len() + open.iter().map(|o| o.chars().count()).sum::<usize>(), false);
                    }
                }
                match ev {
                    Ev::Piece(Piece::Open(_), _, s) => open.push(s),
                    Ev::Piece(Piece::Close(_), ..) => drop(open.pop()),
                    _ => {}
                }
            }
            let found = bidi::levels(&full, (!plain).then_some(rtl as u8));
            let found = found.iter().zip(&kept).filter(|l| *l.1).map(|l| l.0);
            levels = vec![0; text.len() + 1];
            for ((i, c), level) in text.char_indices().zip(found) {
                levels[i] = *level;
                // Zgoda na złamanie przed znakiem sterującym przechodzi na znak za nim.
                if matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}') && allowed[i] {
                    allowed[i + c.len_utf8()] = true;
                }
            }
            if plain {
                // Koniec akapitu ma jego poziom.
                rights = text.split_inclusive('\n').map(|p| bidi::levels(&format!("{}\n", p.trim_end_matches('\n')), None).last().is_some_and(|l| l % 2 == 1)).collect();
            }
        }
        for ev in &events {
            if let Ev::Item(Item { owner, range, .. }) = ev
                && let Kind::Text(t) = &mut self.tree.boxes[*owner].kind
                && **t != text[range.clone()]
            {
                *t = text[range.clone()].into();
            }
        }
        // Kerning działa też przez granicę elementu, np. w `<a>Odry</a>.`, o ile font jest ten sam i nic ich nie rozsuwa.
        let mut joined = vec![false; events.len()];
        let mut last: Option<(usize, &Item)> = None;
        // Obok siebie w tym samym kierunku, czyli bez znaku sterującego i zmiany poziomu na granicy.
        let along = |at: usize| levels.get(at).is_none_or(|l| l % 2 == 0 && levels[text.floor_char_boundary(at - 1)] == *l);
        for (i, ev) in events.iter().enumerate() {
            match ev {
                Ev::Item(item) => {
                    if let Some((j, before)) = last {
                        joined[j] = before.owner != item.owner
                            && before.range.end == item.range.start
                            && along(item.range.start)
                            && spec(&self.tree.boxes[before.owner].style) == spec(&self.tree.boxes[item.owner].style);
                    }
                    last = Some((i, item));
                }
                Ev::Piece(Piece::Open(b) | Piece::Close(b), ..) => {
                    let (border, padding, margin) = self.edges(*b, 0.0);
                    let side = |e: Edges| if matches!(ev, Ev::Piece(Piece::Open(_), ..)) { e.left } else { e.right };
                    last = last.filter(|_| side(border) == 0.0 && side(padding) == 0.0 && side(margin) == 0.0);
                }
                Ev::Piece(..) => last = None,
            }
        }
        let mut out = Pieces { list: Vec::new(), breaks: Vec::new(), levels: Vec::new(), rtl: rights, tabs: text.contains('\t'), noted };
        let mut at = lead;
        for (ev, joined) in events.into_iter().zip(joined) {
            match ev {
                Ev::Item(item) => {
                    at = item.range.end;
                    if levels.is_empty() {
                        self.split_text(item, &text, &allowed, joined, (false, 0), &mut out);
                        continue;
                    }
                    // Każdy odcinek o jednym kierunku układamy osobno.
                    let Item { owner, range, mut wrap } = item;
                    let mut start = range.start;
                    while start < range.end {
                        let next = |&(i, _): &(usize, char)| levels[start + i] != levels[start];
                        let end = text[start..range.end].char_indices().find(next).map_or(range.end, |(i, _)| start + i);
                        self.split_text(Item { owner, range: start..end, wrap }, &text, &allowed, joined && end == range.end, (levels[start] % 2 == 1, start - range.start), &mut out);
                        out.levels.resize(out.list.len(), levels[start]);
                        (start, wrap) = (end, wraps(self.tree.boxes[owner].style.white_space));
                    }
                }
                Ev::Piece(p, wrap, own) => {
                    out.breaks.push(wrap && allowed[at]);
                    out.list.push(p);
                    if !levels.is_empty() {
                        out.levels.push(levels[at]);
                    }
                    at += own.len();
                }
            }
        }
        // Możliwość złamania przed treścią elementu przenosimy przed jego otwarcie, żeby `<a>` nie został pusty.
        for i in (1..out.list.len()).rev() {
            if out.breaks[i] && matches!(out.list[i - 1], Piece::Open(_)) {
                out.breaks.swap(i, i - 1);
            }
        }
        out
    }

    /// Czy tekst staje poziomo w jednym miejscu kolumny. Zwraca też największą liczbę cyfr.
    fn combined(style: &Style) -> Option<u8> {
        let column = matches!(style.writing_mode, WritingMode::VerticalRl | WritingMode::VerticalLr);
        Some(style.rare.text_combine).filter(|n| *n > 0 && column)
    }

    fn collect_text(&self, src: &str, style: &Style, out: &mut String, after_space: &mut bool) {
        let ws = style.white_space;
        let whole = Self::combined(style) == Some(u8::MAX);
        let from = out.len();
        if whole {
            // Odstępy na skraju złożonego tekstu znikają, jak na skraju wiersza.
            *after_space = true;
        }
        for c in src.chars() {
            let c = match c {
                '\r' => continue,
                '\n' if ws == WhiteSpace::PreLine => {
                    while out.ends_with(' ') {
                        out.pop();
                    }
                    *after_space = true;
                    out.push('\n');
                    continue;
                }
                ' ' | '\t' | '\n' | '\x0C' if collapses(ws) => {
                    if *after_space {
                        continue;
                    }
                    *after_space = true;
                    out.push(' ');
                    continue;
                }
                c => c,
            };
            *after_space = false;
            out.push(match c {
                ' ' if style.text_transform == TextTransform::FullWidth => '\u{3000}',
                '!'..='~' if style.text_transform == TextTransform::FullWidth => char::from_u32(c as u32 + 0xFEE0).unwrap_or(c),
                _ => c,
            });
        }
        if matches!(style.text_transform, TextTransform::Uppercase | TextTransform::Lowercase | TextTransform::Capitalize) {
            crate::letters::change(out, from, style.text_transform, style.locale.as_deref());
        }
        if whole {
            while collapses(ws) && out.len() > from && out.ends_with(' ') {
                out.pop();
            }
            *after_space = false;
        }
    }

    /// Dzieli tekst w jednym kierunku na kawałki. `base` to jego początek w tekście pudełka.
    fn split_text(&self, Item { owner, range, wrap }: Item, text: &str, allowed: &[bool], joined: bool, (rtl, base): (bool, usize), out: &mut Pieces) {
        let style = &self.tree.boxes[owner].style;
        let spec = |s| Spec { rtl, ..spec(s) };
        let can_wrap = wraps(style.white_space);
        let soft = style.rare.soft_hyphens;
        let src = &text[range.clone()];
        let solid = Self::combined(style).map_or(Vec::new(), |n| solid(src, n));
        let first_solid = solid.first().map_or(usize::MAX, |s| s.start);
        let mut start = 0;
        let mut cuts: Vec<(usize, bool)> = Vec::new(); // Koniec kawałka i czy kończy go nowa linia.
        for (i, c) in src.char_indices() {
            if i >= first_solid {
                if i > start && solid.iter().any(|s| s.start == i || s.end == i) {
                    cuts.push((i, false));
                    start = i;
                }
                if solid.iter().any(|s| s.contains(&i)) {
                    continue;
                }
            }
            if i > start && can_wrap && allowed[range.start + i] && (soft || style.rare.line_break == LineBreak::Anywhere || !src[..i].ends_with(SOFT_HYPHEN)) {
                cuts.push((i, false));
                start = i;
            }
            if c == '\n' {
                cuts.push((i, true));
                start = i + 1;
            }
        }
        if start < src.len() {
            cuts.push((src.len(), false));
        }
        let mut runs = Vec::new();
        if let Some(c) = text[range.end..].chars().next().filter(|_| joined) {
            runs = self.fonts.shape(&text[range.start..range.end + c.len_utf8()], &spec(style));
            // Gdy następny znak wszedł w ligaturę, nie da się go odciąć.
            let split = runs.iter().flat_map(|r| &r.glyphs).any(|g| g.cluster as usize == src.len());
            runs.iter_mut().for_each(|r| r.glyphs.retain(|g| split && (g.cluster as usize) < src.len()));
            runs.retain(|r| !r.glyphs.is_empty());
        }
        if runs.is_empty() {
            runs = self.fonts.shape(src, &spec(style));
        }
        self.adjust_spacing(style, src, &mut runs);
        let hyphen = if soft && src.contains(SOFT_HYPHEN) { self.fonts.width("-", &spec(style)) } else { 0.0 };
        // Glify idą po kolei, a w piśmie od prawej wstecz, więc każdy kawałek tekstu to ciągły odcinek listy.
        let clusters: Vec<u32> = runs.iter().flat_map(|r| &r.glyphs).map(|g| g.cluster).collect();
        runs.iter_mut().flat_map(|r| &mut r.glyphs).for_each(|g| g.cluster += base as u32);
        let runs = Rc::new(runs);
        let slice = |from: usize, to: usize| {
            let (a, b) = if rtl {
                (clusters.partition_point(|&c| c as usize >= to), clusters.partition_point(|&c| c as usize >= from))
            } else {
                (clusters.partition_point(|&c| (c as usize) < from), clusters.partition_point(|&c| (c as usize) < to))
            };
            Slice { runs: runs.clone(), first: a as u32, count: (b - a) as u32 }
        };
        let mut from = 0;
        let mut first = true;
        for (end, newline) in cuts {
            if let Some(s) = solid.iter().find(|s| s.start == from && s.end == end) {
                let over = matches!(style.rare.unicode_bidi, UnicodeBidi::Override | UnicodeBidi::IsolateOverride);
                let mut runs = self.fonts.combine(&src[from..end], &Spec { rtl: over && style.rtl, ..spec(style) });
                runs.iter_mut().flat_map(|r| &mut r.glyphs).for_each(|g| g.cluster += (s.start + base) as u32);
                let count = runs.iter().map(|r| r.glyphs.len() as u32).sum();
                out.breaks.push(if first { wrap } else { can_wrap } && allowed[range.start + from]);
                out.list.push(Piece::Text { owner, text: Slice { runs: Rc::new(runs), first: 0, count }, w: style.font_size, space: 0.0, hyphen: 0.0 });
                first = false;
            } else if end > from {
                let piece = slice(from, end);
                let hangs = collapses(style.white_space) || style.white_space == WhiteSpace::PreWrap;
                let trailing = end - from - src[from..end].trim_end_matches(|c| matches!(c, ' ' | '\t') || breaks::wide_space(c)).len();
                let mut space = 0.0;
                if trailing > 0 && hangs {
                    let gap = slice(end - trailing, end);
                    // Na końcu wiersza znika także zbliżenie ostatniej litery do odstępu.
                    let last = if rtl { gap.first + gap.count } else { gap.first.wrapping_sub(1) } as usize;
                    let letter = clusters.get(last).filter(|&&c| c as usize + 1 == end - trailing && src.as_bytes()[c as usize].is_ascii_graphic());
                    space = gap.width() - letter.map_or(0.0, |&c| self.kerned(&runs, last, src.as_bytes()[c as usize] as char, style));
                }
                // Kawałek za złożonymi cyframi może się zaczynać tam, gdzie wiersza łamać nie wolno.
                let after = solid.iter().any(|s| s.end == from);
                out.breaks.push(if first { wrap && allowed[range.start] } else { !after || can_wrap && allowed[range.start + from] });
                let hyphen = if src[from..end].ends_with(SOFT_HYPHEN) { hyphen } else { 0.0 };
                out.list.push(Piece::Text { owner, w: piece.width(), text: piece, space, hyphen });
                first = false;
            }
            from = end;
            if newline {
                out.breaks.push(false);
                out.list.push(Piece::Break(Clear::None));
                from += 1;
                first = false;
            }
        }
    }

    /// O ile litera `c`, czyli glif numer `i`, jest szersza sama niż przed odstępem.
    fn kerned(&self, runs: &[Run], mut i: usize, c: char, style: &Style) -> f32 {
        let run = runs.iter().find(|r| i < r.glyphs.len() || { i -= r.glyphs.len(); false });
        let Some((face, g)) = run.map(|r| (&r.face, &r.glyphs[i])) else { return 0.0 };
        let key = (face.id as u64) << 48 | (style.font_size.to_bits() as u64) << 16 | g.id as u64;
        let known = self.letters.borrow().get(&key).copied();
        let own = known.unwrap_or_else(|| {
            let w = self.fonts.width(c.encode_utf8(&mut [0; 4]), &spec(style));
            self.letters.borrow_mut().insert(key, w);
            w
        });
        let kern = own + style.letter_spacing - g.advance;
        // Większa różnica to nie zbliżenie, tylko ligatura albo inny kształt litery.
        if kern.abs() < style.font_size / 5.0 { kern } else { 0.0 }
    }

    fn adjust_spacing(&self, style: &Style, src: &str, runs: &mut [Run]) {
        if style.letter_spacing == 0.0 && style.word_spacing == 0.0 && !src.contains(['\n', '\t']) {
            return;
        }
        let mut shift = 0.0;
        for g in runs.iter_mut().flat_map(|r| &mut r.glyphs) {
            g.x += shift;
            let c = src.as_bytes()[g.cluster as usize];
            let extra = match c {
                // Szerokość tabulatora ustala `tabbed`, gdy wiadomo, w którym miejscu wiersza stoi.
                b'\t' | b'\n' => -g.advance,
                _ if src.get(g.cluster as usize..).is_some_and(|s| s.starts_with([' ', '\u{A0}'])) => style.letter_spacing + style.word_spacing,
                _ => style.letter_spacing,
            };
            if matches!(c, b'\t' | b'\n') {
                g.id = u16::MAX; // Znak sterujący nie ma rysunku.
            }
            g.advance += extra;
            shift += extra;
        }
    }

    /// Czy odstęp na końcu wiersza wystaje za krawędź i nadal go widać. Zwykła złączona spacja po prostu znika.
    fn hangs(&self, owner: Id, text: &Slice) -> bool {
        let b = &self.tree.boxes[owner];
        let Kind::Text(src) = &b.kind else { return false };
        let last = || text.glyphs().map(|g| g.cluster as usize).max().and_then(|i| src.get(i..)?.chars().next());
        b.style.white_space == WhiteSpace::PreWrap || last().is_some_and(breaks::wide_space)
    }

    /// Kawałek tekstu, który zaczyna się w miejscu `x` wiersza, z tabulatorami sięgającymi do kolejnych kolumn.
    fn tabbed(&self, p: &mut Piece, x: f32, rtl: bool) {
        let Piece::Text { owner, text, w, space, .. } = p else { return };
        let b = &self.tree.boxes[*owner];
        let Kind::Text(src) = &b.kind else { return };
        let tab = |g: &Glyph| src.as_bytes().get(g.cluster as usize) == Some(&b'\t');
        if !text.glyphs().any(tab) {
            return;
        }
        let spec = spec(&b.style);
        let step = match b.style.rare.tab_size {
            (px, true) => px,
            (n, _) => n * (self.fonts.width(" ", &spec) + b.style.letter_spacing + b.style.word_spacing),
        };
        // Tabulator węższy niż pół cyfry zlałby się z tekstem, więc sięga do następnej kolumny.
        let least = self.fonts.width("0", &spec) / 2.0;
        let mut runs = Vec::new();
        append(&mut runs, text, 0.0);
        let mut glyphs: Vec<&mut Glyph> = runs.iter_mut().flat_map(|r| &mut r.glyphs).collect();
        // Szerokości w kolejności czytania. `hanging` to odstępy, które zawisną, jeśli wiersz skończy się na tym kawałku.
        let (mut at, mut hanging, mut extra) = (x, 0.0, vec![0.0; glyphs.len()]);
        for i in 0..glyphs.len() {
            let i = if rtl { glyphs.len() - 1 - i } else { i };
            let g = &mut *glyphs[i];
            if tab(g) {
                let gap = if step > 0.0 { step - at.rem_euclid(step) } else { 0.0 };
                let new = if gap < least { gap + step } else { gap };
                extra[i] = new - g.advance;
                g.advance = new;
            }
            at += g.advance;
            hanging = if matches!(src.as_bytes().get(g.cluster as usize), Some(b' ' | b'\t')) { hanging + g.advance } else { 0.0 };
        }
        let mut shift = 0.0;
        for (g, extra) in glyphs.into_iter().zip(extra) {
            g.x += shift;
            shift += extra;
        }
        (*text, *w) = (runs.into(), at - x);
        if b.style.white_space == WhiteSpace::PreWrap {
            *space = hanging;
        }
    }

    fn cached_pieces(&mut self, id: Id) -> Rc<Pieces> {
        if let Some(p) = self.pieces.get(&id) {
            return p.clone();
        }
        if self.tree.leads.contains_key(&id) {
            // `text-transform` zmienia tekst w pudełkach, więc każdy wariant zaczyna od oryginału.
            let texts: Vec<(Id, Kind)> = self.tree.leads[&id].iter().map(|s| (s.0, self.tree.boxes[s.0].kind.clone())).collect();
            self.swap_lead(id);
            let lead = Rc::new(self.pieces(id));
            self.swap_lead(id);
            self.lead_pieces.insert(id, lead);
            texts.into_iter().for_each(|(b, k)| self.tree.boxes[b].kind = k);
        }
        let p = Rc::new(self.pieces(id));
        self.pieces.insert(id, p.clone());
        p
    }

    /// Nakłada style z `::first-line`, a wywołane drugi raz przywraca zwykłe.
    fn swap_lead(&mut self, id: Id) {
        for (b, s) in self.tree.leads.get_mut(&id).into_iter().flatten() {
            std::mem::swap(&mut self.tree.boxes[*b].style, s);
        }
    }

    /// Najmniejsza i największa szerokość wierszy.
    pub(crate) fn lines_intrinsic(&mut self, id: Id) -> (f32, f32) {
        let pieces = self.cached_pieces(id);
        let indent = self.tree.boxes[id].style.text_indent.resolve(0.0);
        let Some(lead) = self.lead_pieces.get(&id).cloned() else { return self.pieces_intrinsic(&pieces, indent) };
        // Do pierwszego wiersza trafia przynajmniej pierwsze słowo, a najwyżej wszystko przed pierwszym twardym końcem.
        let rest = |list: &[Piece]| list.iter().position(|p| matches!(p, Piece::Break(_))).map_or(list.len(), |i| i + 1);
        let word = lead.breaks.iter().enumerate().position(|(i, b)| *b && lead.list[..i].iter().any(|p| matches!(p, Piece::Text { .. } | Piece::Atomic(_))));
        let word = word.unwrap_or(lead.list.len());
        self.swap_lead(id);
        let first = (self.pieces_intrinsic(&lead.part(0..word), indent).0, self.pieces_intrinsic(&lead.part(0..rest(&lead.list)), indent).1);
        self.swap_lead(id);
        let min = self.pieces_intrinsic(&pieces, 0.0).0;
        let max = self.pieces_intrinsic(&pieces.part(rest(&pieces.list)..pieces.list.len()), 0.0).1;
        (min.max(first.0), max.max(first.1))
    }

    fn pieces_intrinsic(&mut self, pieces: &Pieces, indent: f32) -> (f32, f32) {
        let (mut min, mut max): (f32, f32) = (0.0, 0.0);
        let (mut word, mut line, mut space) = (indent, indent, 0.0f32);
        let (mut floats, mut row) = (0.0f32, FloatRow::default());
        // Spacja po słowie liczy się do minimum dopiero wtedy, gdy nie wolno za nią złamać wiersza.
        let mut hanging = 0.0f32;
        for (i, (p, &can_break)) in pieces.list.iter().zip(&pieces.breaks).enumerate() {
            // Przed pierwszym kawałkiem nie ma czego łamać, a `word` niesie już wcięcie.
            if can_break && i > 0 {
                min = min.max(word);
                (word, hanging) = (0.0, 0.0);
            }
            let mut wide = None;
            if pieces.tabs {
                let p = wide.insert(p.clone());
                self.tabbed(p, line, pieces.levels.get(i).is_some_and(|l| l % 2 == 1));
            }
            let p = wide.as_ref().unwrap_or(p);
            let (mn, mx, sp) = match p {
                Piece::Text { owner, w, space, hyphen, .. } => {
                    let anywhere = self.tree.boxes[*owner].style.overflow_wrap == OverflowWrap::Anywhere;
                    (if anywhere { 0.0 } else { w - space + hyphen }, *w, Some(*space))
                }
                Piece::Open(b) => {
                    let e = self.edges(*b, 0.0);
                    (e.0.left + e.1.left + e.2.left, e.0.left + e.1.left + e.2.left, None)
                }
                Piece::Close(b) => {
                    let e = self.edges(*b, 0.0);
                    (e.0.right + e.1.right + e.2.right, e.0.right + e.1.right + e.2.right, None)
                }
                Piece::Atomic(b) => {
                    let (a, b) = self.outer_intrinsic(*b);
                    (a, b, Some(0.0))
                }
                Piece::Float(b) => {
                    let (a, w) = self.outer_intrinsic(*b);
                    min = min.max(a);
                    floats = floats.max(row.add(&self.tree.boxes[*b].style, w));
                    continue;
                }
                Piece::Absolute(_) => continue,
                Piece::Break(_) => {
                    max = max.max(line - space);
                    min = min.max(word);
                    (line, word, space, hanging) = (0.0, 0.0, 0.0, 0.0);
                    continue;
                }
            };
            word += mn;
            line += mx;
            // Sama granica elementu niczego nie zmienia.
            if let Some(sp) = sp {
                word += hanging;
                // Spacje zachowane przez `pre-wrap` na końcu akapitu zajmują miejsce, dopóki się mieszczą.
                let kept = matches!(p, Piece::Text { owner, .. } if self.tree.boxes[*owner].style.white_space == WhiteSpace::PreWrap);
                (space, hanging) = (if kept { 0.0 } else { sp }, sp);
            }
        }
        (min.max(word), max.max(line - space) + floats)
    }

    /// Układa wiersze w kontenerze o szerokości treści `width`. Zwraca wysokość treści.
    /// `origin` to położenie treści w układzie elementów pływających.
    pub(crate) fn layout_lines(&mut self, id: Id, width: f32, height: Option<f32>, floats: &mut Floats, origin: (f32, f32)) -> f32 {
        let pieces = self.cached_pieces(id);
        if pieces.list.is_empty() {
            // Bez treści nie ma wiersza, więc font strony nie jest potrzebny.
            self.tree.boxes[id].lines = Vec::new();
            return 0.0;
        }
        let plain = self.tree.boxes[id].style.clone();
        // Pierwszy wiersz z `::first-line` układa się z własnymi kawałkami, a następne wracają do zwykłych.
        let mut lead = self.lead_pieces.get(&id).cloned();
        if lead.is_some() {
            self.swap_lead(id);
        }
        let mut style = self.tree.boxes[id].style.clone();
        let min_height = |l: &Self, s: &Style| s.line_height_px(l.fonts.metrics(&spec(s)).line_height());
        let mut min_line = min_height(self, &style);
        let mut lines: Vec<Line> = Vec::new();
        // W samej podstawie ruby miejsce na dopiski robi dopiero wiersz, w którym stoi para.
        let noted = pieces.noted && !self.tree.noted.contains_key(&id);
        // Dopiski pierwszego wiersza mogą wejść w odstęp nad treścią.
        let mut room = self.flows.room;
        let mut open: Vec<Id> = Vec::new();
        let (mut i, mut y) = (0, 0.0f32);
        let Pieces { list: mut pending, mut breaks, mut levels, .. } = Pieces::clone(lead.as_ref().unwrap_or(&pieces));
        let trim = std::mem::take(&mut self.trim);
        // Wysokość do punktu ucięcia. Dalsze wiersze wyznaczają już tylko położenie tego, co wyjęte z przepływu.
        let mut kept = None;
        let (mut first, mut paragraph) = (true, 0);
        let mut higher = None;
        let (narrow, limit) = self.even(id, &pieces, floats, origin, width, height);
        while i < pending.len() {
            if lead.is_some() && !lines.is_empty() {
                self.swap_lead(id);
                lead = None;
                style = plain.clone();
                min_line = min_height(self, &style);
                let done = std::mem::take(&mut pending);
                Pieces { list: pending, breaks, levels, .. } = Pieces::clone(&pieces);
                i = resume(&done[..i], &mut pending, &mut breaks, &mut levels);
                continue;
            }
            let mark = self.block_ellipsis(id).map(|t| self.phrase(&t, &plain, *pieces.rtl.get(paragraph).or(pieces.rtl.last()).unwrap_or(&false)));
            let reserve = mark.as_ref().map_or(0.0, Slice::width);
            // Założona wysokość wiersza. Gdy wyższy wiersz trafia na węższe miejsce, układamy go jeszcze raz.
            let (tall, again, locked) = higher.take().unwrap_or((min_line, false, false));
            let start = (floats.len(), open.clone());
            let (mut left, mut right) = floats.wrap(origin.1 + y, tall, origin.0, origin.0 + width);
            let indent = if first { style.text_indent.resolve(width) } else { 0.0 };
            let mut x = indent;
            let line_start = i;
            let mut last_break: Option<usize> = None;
            let mut content = false;
            let mut forced = false;
            let mut cleared = Clear::None;
            let mut broken = false;
            // Blokowe elementy pozycjonowane, które wypadły za treścią wiersza.
            let mut below: Vec<Id> = Vec::new();
            // Elementy pływające, które nie zmieściły się obok treści, i ich miejsce w kolejności.
            let mut late: Vec<(usize, Id)> = Vec::new();
            // Do tego kawałka wiadomo już, że tekst się nie mieści.
            let mut stuck = 0;
            // Odstęp na końcu ostatniego tekstu. Zniknie, jeśli wiersz skończy się na zamknięciach elementów.
            let mut trailing = 0.0;
            while i < pending.len() {
                let room = |hyphen: f32| hyphen == 0.0 || x + hyphen + reserve <= right - left + 0.01;
                if breaks[i] && content && !matches!(pending[i - 1], Piece::Text { hyphen, .. } if !room(hyphen)) {
                    last_break = Some(i);
                }
                if pieces.tabs {
                    // Kolumny liczą się od krawędzi treści, a nie od elementu pływającego.
                    let start = if levels.first().is_some_and(|l| l % 2 == 1) { origin.0 + width - right } else { left - origin.0 };
                    self.tabbed(&mut pending[i], x + start, levels.get(i).is_some_and(|l| l % 2 == 1));
                }
                let (w, space) = match &pending[i] {
                    Piece::Text { w, space, .. } => (*w, *space),
                    p @ (Piece::Open(_) | Piece::Close(_)) => (self.side(p, width), 0.0),
                    Piece::Atomic(b) => {
                        self.layout_atomic(*b, width, height);
                        if self.tree.boxes[*b].kind == Kind::Ruby {
                            let edge = |p: &&Piece| !matches!(p, Piece::Open(_) | Piece::Close(_));
                            let text = |p: Option<&Piece>| matches!(p, Some(Piece::Text { .. }));
                            let beside = (text(pending[line_start..i].iter().rev().find(edge)), text(pending[i + 1..].iter().find(edge)));
                            self.overhang(*b, beside);
                        }
                        let b = &self.tree.boxes[*b];
                        (b.w + b.margin.h(), 0.0)
                    }
                    Piece::Float(b) => {
                        // Element pływający trafia obok bieżącego wiersza, jeśli się zmieści, a inaczej pod niego.
                        // Liczy się też dalszy tekst, którego nie da się od wiersza oderwać.
                        let end = x + self.unbroken(&pending, &breaks, i + 1, width).0;
                        let end = if end <= x { x - trailing } else { end };
                        if end > right - left + 0.01
                            && let Some(b) = last_break.filter(|&b| b < i)
                        {
                            i = b;
                            break;
                        }
                        self.layout_atomic(*b, width, height);
                        let fw = self.tree.boxes[*b].w + self.tree.boxes[*b].margin.h();
                        let fits = !content || end + fw <= right - left;
                        // Pod wierszem stanie dopiero wtedy, gdy znamy jego wysokość. Następne nie mogą go wyprzedzić.
                        if !fits || !late.is_empty() {
                            late.push((i, *b));
                        } else {
                            self.place_float(*b, floats, origin, width, origin.1 + y);
                            (left, right) = floats.wrap(origin.1 + y, tall, origin.0, origin.0 + width);
                        }
                        i += 1;
                        continue;
                    }
                    Piece::Absolute(b) => {
                        if style.rtl {
                            self.from_right.insert(*b);
                        }
                        let own = &mut self.tree.boxes[*b];
                        (own.x, own.y) = (if style.rtl { right - origin.0 - x } else { left - origin.0 + x }, y);
                        if own.style.was_block {
                            own.x = if style.rtl { width } else { 0.0 };
                            if content {
                                below.push(*b);
                            }
                        }
                        i += 1;
                        continue;
                    }
                    Piece::Break(side) => {
                        cleared = *side;
                        i += 1;
                        forced = true;
                        // Element, który kończy się zaraz za łamaniem, nie sięga następnego wiersza.
                        i += pending[i..].iter().take_while(|p| matches!(p, Piece::Close(_))).count();
                        break;
                    }
                };
                let avail = if lines.len() >= narrow { limit.min(right - left) } else { right - left } - reserve;
                // Margines na błąd zaokrągleń, żeby tekst nie łamał się we własnej szerokości.
                trailing = match pending[i] {
                    Piece::Open(_) | Piece::Close(_) => trailing,
                    _ => 0.0,
                };
                let over = x + w - space - trailing - avail - 0.01;
                if over > 0.0 && i >= stuck {
                    // Rozstrzyga koniec całego niełamliwego fragmentu, bo ujemny margines oddaje miejsce.
                    let (rest, end) = self.unbroken(&pending, &breaks, i + 1, width);
                    if over + rest > 0.0 {
                        stuck = end;
                    }
                }
                if over > 0.0 && i < stuck {
                    if let Some(b) = last_break {
                        i = b;
                        break;
                    }
                    let cut = |force| {
                        let Piece::Text { owner, text, .. } = &pending[i] else { return None };
                        let s = &self.tree.boxes[*owner].style;
                        let splits = wraps(s.white_space) && (s.overflow_wrap != OverflowWrap::Normal || s.word_break == WordBreak::BreakWord);
                        let rtl = levels.get(i).is_some_and(|l| l % 2 == 1);
                        splits.then(|| text.split(avail - x, force, rtl))?.map(|p| (*owner, p))
                    };
                    let part = cut(false);
                    if !content && part.is_none() && (mark.is_none() || over > reserve) && (left > origin.0 || right < origin.0 + width) {
                        // Obok elementów pływających nie zmieści się nawet kawałek słowa: schodzimy niżej.
                        if let Some(next) = floats.next_room(origin.1 + y) {
                            y = next - origin.1;
                            (left, right) = floats.wrap(origin.1 + y, tall, origin.0, origin.0 + width);
                            continue;
                        }
                    }
                    if mark.is_some() {
                        // Wielokropek może stanąć po dowolnym znaku, a łącznik się wtedy nie pojawia.
                        broken = true;
                        let (mut from, over) = (indent, i);
                        i = line_start;
                        while i < over {
                            let (w, space) = match &pending[i] {
                                Piece::Text { w, space, .. } => (*w, *space),
                                Piece::Atomic(b) => (self.tree.boxes[*b].w + self.tree.boxes[*b].margin.h(), 0.0),
                                p => (self.side(p, width), 0.0),
                            };
                            if from + w - space > avail + 0.01 {
                                break;
                            }
                            from += w;
                            i += 1;
                        }
                        if let Piece::Text { owner, text, .. } = &pending[i]
                            && let Some(parts) = text.split(avail - from, false, levels.get(i).is_some_and(|l| l % 2 == 1))
                        {
                            cut_text(*owner, parts, i, &mut pending, &mut breaks, &mut levels);
                            i += 1;
                        }
                        break;
                    }
                    if let Some((owner, parts)) = part.or_else(|| cut(!content)) {
                        cut_text(owner, parts, i, &mut pending, &mut breaks, &mut levels);
                        i += 1;
                        break;
                    }
                }
                x += w;
                trailing += space;
                content |= matches!(pending[i], Piece::Text { .. } | Piece::Atomic(_));
                i += 1;
            }
            let end = i;
            let rtl = *pieces.rtl.get(paragraph).or(pieces.rtl.last()).unwrap_or(&false);
            let mut shown = Cow::Borrowed(&pending[line_start..end]);
            // Wyraz podzielony na miękkim łączniku dostaje widoczny łącznik.
            if !forced && !broken && end < pending.len()
                && matches!(shown.last(), Some(Piece::Text { hyphen, .. }) if *hyphen > 0.0)
                && let Some(Piece::Text { owner, text, w, hyphen, .. }) = shown.to_mut().last_mut()
            {
                let mut runs = Vec::new();
                append(&mut runs, text, 0.0);
                append(&mut runs, &Slice::from(self.fonts.shape("-", &spec(&self.tree.boxes[*owner].style))), *w);
                *text = runs.into();
                *w += *hyphen;
            }
            let last = end >= pending.len() || forced;
            if floats.shaped() {
                // Przy łuku wiersz zaczyna się w pełnym pikselu, żeby litery nie rozmywały się w każdym inaczej.
                (left, right) = (left.round(), right.round());
            }
            let lb = LineBox { left: left - origin.0, avail: right - left, indent, y, last, mark, rtl, lead: lead.is_some(), bare: Vec::new() };
            let mut line = if levels.is_empty() {
                self.finish_line(id, &shown, &mut open, lb, width)
            } else {
                let (shown, bare) = self.visual(&shown, &levels[line_start..end], &mut open, rtl);
                self.finish_line(id, &shown, &mut Vec::new(), LineBox { bare, ..lb }, width)
            };
            // Po zwężeniu część treści mogła spaść niżej i wiersz znów jest niski, więc raz sprawdzamy też jego własną wysokość.
            let lower = again && !locked && line.h < tall - 0.01;
            if (line.h > tall + 0.01 || lower) && floats.len() > 0 {
                let band = floats.wrap(origin.1 + y, line.h, origin.0, origin.0 + width);
                if lower && band.1 - band.0 > right - left + 0.01 || !lower && (band.0 > left + 0.01 || band.1 < right - 0.01) {
                    higher = Some((line.h, true, lower || locked));
                    i = line_start;
                    floats.truncate(start.0);
                    open = start.1;
                    continue;
                }
            }
            paragraph += forced as usize;
            if line.h > 0.0 || !line.frags.is_empty() || forced {
                if line.h == 0.0 && forced {
                    // Wysokość pustego wiersza daje element z `<br>`, a poza trybem zgodności co najmniej kontener.
                    let closed = pending[line_start..end].iter().rev().map_while(|p| if let Piece::Close(b) = p { Some(*b) } else { None }).last();
                    let owner = closed.or(open.last().copied()).unwrap_or(id);
                    let s = &self.tree.boxes[owner].style;
                    let m = self.fonts.metrics(&spec(s));
                    let own = s.line_height_px(m.line_height());
                    line.h = if owner == id || self.doc.quirks == Quirks::No { own.max(min_line) } else { own };
                    // Pusty tekst trzyma linię bazową wiersza.
                    let base = m.ascent + ((own - m.ascent - m.descent) / 2.0).floor();
                    line.base = base;
                    line.frags = vec![Frag::Text { owner, x: left - origin.0, y: y + base, w: 0.0, runs: Vec::new() }];
                }
                let first = lines.is_empty() && kept.is_none();
                if self.clamp.is_some() && (self.clamped() || !first && self.clamp_point()) {
                    kept.get_or_insert(y);
                    for p in &pending[line_start..end] {
                        if let Piece::Open(b) | Piece::Atomic(b) | Piece::Float(b) = p {
                            self.suppress(*b);
                        }
                    }
                } else if let Some(c) = &mut self.clamp {
                    (c.lines, c.after) = (c.lines + 1, true);
                }
                if noted && kept.is_none() {
                    let push = self.make_room(&line, &style, &mut room);
                    line.shift(&mut self.tree.boxes, 0.0, push);
                    // Odstęp należy do wiersza, żeby kolumny cięły treść między wierszami.
                    (line.y, line.h, line.base) = (line.y - push, line.h + push, line.base + push);
                }
                if lines.is_empty() && trim {
                    let push = self.room_over(&style, &line);
                    line.shift(&mut self.tree.boxes, 0.0, -push);
                    (line.y, line.h, line.base) = (line.y + push, line.h - push, line.base - push);
                }
                y += line.h;
                if kept.is_none() {
                    lines.push(line);
                }
            }
            below.into_iter().for_each(|b| self.tree.boxes[b].y = y);
            for (_, b) in late.into_iter().filter(|l| l.0 < end) {
                self.place_float(b, floats, origin, width, origin.1 + y);
            }
            if cleared != Clear::None {
                let below = floats.clear(cleared) - origin.1;
                self.broken = (id, below);
                y = y.max(below);
            }
            first = false;
        }
        if lead.is_some() {
            self.swap_lead(id);
        }
        let mut y = kept.unwrap_or(y);
        // Dopiski pod ostatnim wierszem też zajmują miejsce.
        if noted {
            let below = -room.min(0.0);
            lines.iter_mut().rev().take(1).for_each(|l| l.h += below);
            y += below;
        } else if self.tree.annotated && let Some(l) = lines.last() {
            self.make_room(l, &style, &mut room);
        }
        self.flows.room = room.max(0.0);
        let b = &mut self.tree.boxes[id];
        lines.shrink_to_fit();
        b.lines = lines;
        y
    }

    /// Dla `text-wrap: balance` i `pretty` numer pierwszego zwężonego wiersza i jego szerokość.
    /// Zwężenie nigdy nie dodaje wierszy.
    fn even(&mut self, id: Id, pieces: &Pieces, floats: &Floats, origin: (f32, f32), width: f32, height: Option<f32>) -> (usize, f32) {
        const NONE: (usize, f32) = (usize::MAX, 0.0);
        let style = self.tree.boxes[id].style.clone();
        let balance = style.rare.wrap_style == WrapStyle::Balance;
        if !(balance || style.rare.wrap_style == WrapStyle::Pretty) || !wraps(style.white_space) || floats.next_edge(origin.1).is_some() {
            return NONE;
        }
        // Przy `line-clamp` wyrównują się dopiero wiersze, które zostają, a w ostatnim trzeba zmieścić wielokropek.
        let kept = match &mut self.clamp {
            Some(c) if !c.even => {
                c.uneven = true;
                return NONE;
            }
            Some(c) => c.kept(),
            None => None,
        };
        let reserve = kept.and(style.rare.block_ellipsis.as_deref()).map_or(0.0, |t| self.phrase(t, &style, style.rtl).width());
        // Szerokość, odstęp na końcu i czy wolno złamać przed kawałkiem.
        let mut units: Vec<(f32, f32, bool)> = Vec::with_capacity(pieces.list.len());
        for (p, &can) in pieces.list.iter().zip(&pieces.breaks) {
            units.push(match p {
                Piece::Text { w, space, .. } => (*w, *space, can),
                Piece::Open(_) | Piece::Close(_) => (self.side(p, width), 0.0, can),
                Piece::Atomic(b) => {
                    self.layout_atomic(*b, width, height);
                    let b = &self.tree.boxes[*b];
                    (b.w + b.margin.h(), 0.0, can)
                }
                Piece::Absolute(_) => (0.0, 0.0, can),
                Piece::Float(_) | Piece::Break(_) => return NONE,
            });
        }
        // Początki wierszy o szerokości `avail`, zwężonej od wiersza `from`. Nic, gdy jakieś słowo się nie mieści.
        let indent = style.text_indent.resolve(width);
        // Z `line-clamp` ostatni wpis to początek ukrytej treści.
        let lines = |from: usize, limit: f32| -> Option<Vec<(usize, f32)>> {
            let mut out = vec![(0, 0.0)];
            let (mut x, mut last, mut i) = (indent, None, 0);
            while i < units.len() {
                let (w, space, can) = units[i];
                if can && i > out.last()?.0 {
                    last = Some((i, x - units[i - 1].1));
                }
                let avail = if out.len() > from { limit } else { width } - if Some(out.len()) == kept { reserve } else { 0.0 };
                if x + w - space > avail + 0.01 {
                    let (at, end) = last.take()?;
                    out.last_mut()?.1 = end;
                    out.push((at, 0.0));
                    if kept.is_some_and(|k| out.len() > k) {
                        break;
                    }
                    (i, x) = (at, 0.0);
                    continue;
                }
                x += w;
                i += 1;
            }
            Some(out)
        };
        let Some(natural) = lines(usize::MAX, 0.0) else { return NONE };
        let n = natural.len();
        if n < 2 || n > 10 {
            return NONE;
        }
        if balance {
            let (mut lo, mut hi) = (0.0, width);
            while hi - lo > 0.5 {
                let mid = (lo + hi) / 2.0;
                if lines(0, mid).is_some_and(|l| l.len() <= n && (kept != Some(n - 1) || l.last().map(|l| l.0) >= natural.last().map(|l| l.0))) { hi = mid } else { lo = mid }
            }
            return (0, hi);
        }
        // `pretty` rusza tylko koniec akapitu, i to wtedy, gdy w ostatnim wierszu zostało jedno słowo.
        let alone = |l: &[(usize, f32)]| l.last().is_some_and(|&(at, _)| !units[at + 1..].iter().any(|u| u.2));
        let from = n.saturating_sub(4);
        let mut l = natural;
        for _ in 0..8 {
            if !alone(&l) {
                return if l.len() == n && from < n { (from, l[from..n - 1].iter().map(|l| l.1).fold(0.0, f32::max)) } else { NONE };
            }
            let widest = l[from..l.len() - 1].iter().map(|l| l.1).fold(0.0, f32::max);
            match lines(from, widest - 0.5).filter(|l| l.len() == n) {
                Some(next) => l = next,
                None => break,
            }
        }
        NONE
    }

    /// Szerokość od kawałka `from` do najbliższego miejsca, w którym wolno złamać wiersz, bez odstępu na końcu,
    /// i numer kawałka za tym miejscem.
    fn unbroken(&self, pieces: &[Piece], breaks: &[bool], from: usize, width: f32) -> (f32, usize) {
        let (mut sum, mut trailing, mut i) = (0.0, 0.0, from);
        while i < pieces.len() && !breaks[i] {
            match &pieces[i] {
                Piece::Text { w, space, .. } => (sum, trailing) = (sum + w, *space),
                p @ (Piece::Open(_) | Piece::Close(_)) => sum += self.side(p, width),
                Piece::Float(_) | Piece::Absolute(_) => {}
                Piece::Atomic(_) | Piece::Break(_) => break,
            }
            i += 1;
        }
        (sum - trailing, i)
    }

    /// Lewa krawędź zaczynającego się elementu albo prawa kończącego się.
    fn side(&self, p: &Piece, width: f32) -> f32 {
        match p {
            Piece::Open(b) => { let e = self.edges(*b, width); e.0.left + e.1.left + e.2.left }
            Piece::Close(b) => { let e = self.edges(*b, width); e.0.right + e.1.right + e.2.right }
            _ => 0.0,
        }
    }

    /// Układa kawałki wiersza w kolejności na ekranie. Element rozcięty przez pismo w drugą stronę otwiera się kilka razy.
    /// Druga lista mówi, które otwarcia i zamknięcia są tylko takim przecięciem.
    fn visual(&self, pieces: &[Piece], levels: &[u8], open: &mut Vec<Id>, rtl: bool) -> (Vec<Piece>, Vec<bool>) {
        struct Leaf {
            piece: Option<Piece>,
            level: u8,
            boxes: Vec<Id>,
        }
        // Granica izolowanego elementu dzieli tekst o tym samym poziomie, choć sama nic nie rysuje.
        const EDGE: usize = usize::MAX;
        let isolated = |b: &Id| self.tree.boxes[*b].style.rare.unicode_bidi != UnicodeBidi::Normal;
        let mut marks: Vec<(usize, u8)> = Vec::new();
        let mut leaves: Vec<Leaf> = Vec::new();
        let (mut starts, mut ends): (HashMap<Id, usize>, HashMap<Id, usize>) = Default::default();
        for (p, &level) in pieces.iter().zip(levels) {
            match p {
                Piece::Open(b) => {
                    if isolated(b) {
                        marks.push((leaves.len(), level));
                    }
                    open.push(*b);
                    starts.insert(*b, leaves.len());
                }
                Piece::Close(b) => {
                    if starts.get(b) == Some(&leaves.len()) {
                        // Pusty element też może mieć tło i krawędzie.
                        leaves.push(Leaf { piece: None, level, boxes: open.clone() });
                    }
                    ends.insert(*b, leaves.len() - 1);
                    if isolated(b) {
                        marks.push((leaves.len(), level));
                    }
                    open.pop();
                }
                Piece::Text { .. } | Piece::Atomic(_) => leaves.push(Leaf { piece: Some(p.clone()), level, boxes: open.clone() }),
                Piece::Float(_) | Piece::Absolute(_) | Piece::Break(_) => {}
            }
        }
        // Spacja kończąca wiersz znika, zanim kolejność się odwróci.
        let end = leaves.iter().rposition(|l| l.piece.is_some());
        let mut hanging = None;
        if let Some(Leaf { piece: Some(Piece::Text { owner, text, w, space, .. }), level, .. }) = end.map(|i| &mut leaves[i])
            && *space > 0.0
        {
            if !rtl && level.is_multiple_of(2) && self.hangs(*owner, text) {
                hanging = end;
            } else {
            let right = level.is_multiple_of(2);
            let edge = if right { *w - *space } else { *space };
            let before = text.glyphs().filter(|g| g.x - text.origin() < edge - 0.01).count() as u32;
            (text.first, text.count) = if right { (text.first, before) } else { (text.first + before, text.count - before) };
            (*w, *space) = (*w - *space, 0.0);
            }
        }
        let mut all: Vec<(usize, u8)> = leaves.iter().map(|l| l.level).enumerate().collect();
        for (at, level) in marks.into_iter().rev() {
            all.insert(at, (EDGE, level));
        }
        let order: Vec<usize> = bidi::visual(&all.iter().map(|l| l.1).collect::<Vec<_>>()).into_iter().map(|i| all[i].0).filter(|&l| l != EDGE).collect();
        let (mut out, mut bare) = (Vec::new(), Vec::new());
        let mut stack: Vec<Id> = Vec::new();
        // Czy w odcinku elementu `b` od miejsca `from` leży jego lewa i prawa krawędź.
        let edges = |b: Id, from: usize| {
            let part: Vec<usize> = order[from..].iter().copied().take_while(|&l| leaves[l].boxes.contains(&b)).collect();
            let has = |m: &HashMap<Id, usize>| m.get(&b).is_some_and(|l| part.contains(l));
            let (start, end) = (has(&starts), has(&ends));
            if self.tree.boxes[b].style.rtl { (end, start) } else { (start, end) }
        };
        let mut right: HashMap<Id, bool> = HashMap::new();
        for (i, &l) in order.iter().enumerate() {
            let boxes = &leaves[l].boxes;
            let same = stack.iter().zip(boxes).take_while(|(a, b)| a == b).count();
            for b in stack.drain(same..).rev() {
                out.push(Piece::Close(b));
                bare.push(!right[&b]);
            }
            for &b in &boxes[same..] {
                let (l, r) = edges(b, i);
                right.insert(b, r);
                out.push(Piece::Open(b));
                bare.push(!l);
                stack.push(b);
            }
            if let Some(p) = &leaves[l].piece {
                let mut p = p.clone();
                if let Piece::Text { space, .. } = &mut p
                    && (hanging != Some(l) || i + 1 < order.len())
                {
                    *space = 0.0;
                }
                out.push(p);
                bare.push(false);
            }
        }
        for b in stack.into_iter().rev() {
            out.push(Piece::Close(b));
            bare.push(!right[&b]);
        }
        (out, bare)
    }

    fn finish_line(&mut self, id: Id, pieces: &[Piece], open: &mut Vec<Id>, lb: LineBox, width: f32) -> Line {
        let container = self.tree.boxes[id].style.clone();
        let root = self.fonts.metrics(&spec(&container));
        // Pionowy zasięg wiersza względem jego linii bazowej.
        // W `vertical-lr` pierwszy wiersz jest z lewej, a litery stoją górą w prawo. Liczymy jak zwykle, a na końcu odbijamy wiersz.
        let flipped = container.writing_mode == WritingMode::VerticalLr;
        let over = |e: &Edges| if flipped { e.bottom } else { e.top };
        // Na starych stronach (quirks) kontener i element śródliniowy bez własnego tekstu nie narzucają wysokości wiersza.
        // Dlatego wiersz z samym obrazkiem ma tam wysokość obrazka. Wyjątkiem jest wiersz z punktorem listy.
        let quirks = self.doc.quirks != Quirks::No && (lb.y > 0.0 || self.tree.boxes[id].marker.is_none());
        // Bez tekstu w środku pudełko w kolumnie stoi na jej osi, a w zwykłym wierszu na linii bazowej.
        let centered = spec(&container).stance != Stance::Along;
        let mut extents = Extents { line: if quirks { NONE } else { leading(container.line_height_px(root.line_height()), &root) }, edges: Vec::new() };
        let has_content = pieces.iter().any(|p| match p {
            // Znak zerowej szerokości też jest treścią. Pusty jest tylko wiersz z samych złączonych odstępów.
            Piece::Text { w, space, .. } => *w > 0.0 || *space == 0.0,
            Piece::Atomic(_) => true,
            Piece::Open(b) | Piece::Close(b) => {
                let e = self.edges(*b, width);
                let side = |e: &Edges| if matches!(p, Piece::Open(_)) { e.left } else { e.right };
                [e.0, e.1, e.2].iter().any(|e| side(e) != 0.0)
            }
            _ => false,
        });
        struct Open {
            id: Id,
            x: f32,
            first: bool,
            shift: f32,
            part: usize,
            slot: usize,
        }
        let mut hung = 0.0; // Szerokość odstępów wystających za koniec treści.
        let bare = |i: usize| lb.bare.get(i).is_some_and(|b| *b);
        let mut x = if lb.rtl { 0.0 } else { lb.indent };
        let mut frags: Vec<Frag> = Vec::new();
        let mut pins: Vec<(Id, f32)> = Vec::new();
        let mut shifts: Vec<(f32, usize)> = Vec::new(); // Przesunięcie linii bazowej i numer zasięgu dla każdej części.
        let mut stack: Vec<Open> = Vec::new();
        let trailing = pieces
            .iter()
            .rev()
            .find_map(|p| match p {
                Piece::Text { space, .. } => Some(*space),
                Piece::Atomic(_) => Some(0.0),
                _ => None,
            })
            .unwrap_or(0.0);
        let last_text = pieces.iter().rposition(|p| matches!(p, Piece::Text { .. }));

        let led = lb.lead && self.tree.leads.contains_key(&id);
        // Położenie treści, która nie leży w żadnym elemencie. Zmienia je tylko `vertical-align` w `::first-line`.
        let base = if led {
            let lh = container.line_height_px(root.line_height());
            let part = extents.part(&container.vertical_align, 0);
            let shift = if part == 0 { vertical_shift(&container.vertical_align, &container, &root, leading(lh, &root), lh) } else { 0.0 };
            extents.grow(part, leading(lh, &root), shift);
            (shift, part)
        } else {
            (0.0, 0)
        };

        let open_box = |this: &Self, extents: &mut Extents, stack: &mut Vec<Open>, frags: &mut Vec<Frag>, shifts: &mut Vec<(f32, usize)>, b: Id, x: f32, first: bool| {
            let s = &this.tree.boxes[b].style;
            let m = this.fonts.metrics(&spec(s));
            let (parent_shift, parent_part) = stack.last().map_or(base, |o| (o.shift, o.part));
            let parent_style = stack.last().map_or(&container, |o| &this.tree.boxes[o.id].style);
            let pm = this.fonts.metrics(&spec(parent_style));
            let lh = s.line_height_px(m.line_height());
            let part = extents.part(&s.vertical_align, parent_part);
            let shift = if part == parent_part { parent_shift + vertical_shift(&s.vertical_align, parent_style, &pm, leading(lh, &m), lh) } else { 0.0 };
            let e = this.edges(b, width);
            if !quirks || e.0.h() + e.1.h() + e.2.h() != 0.0 {
                extents.grow(part, leading(lh, &m), shift);
            }
            frags.push(Frag::Box { owner: b, x, y: 0.0, w: 0.0, h: 0.0, first, last: false });
            shifts.push((shift, part));
            stack.push(Open { id: b, x, first, shift, part, slot: frags.len() - 1 });
        };
        // Tło `::first-line` leży pod tekstem wiersza jak tło elementu śródliniowego.
        let backed = led && (container.bg_color.resolve(container.color).a > 0 || container.rare.bg_image.is_some());
        if backed {
            frags.push(Frag::Box { owner: id, x, y: 0.0, w: 0.0, h: 0.0, first: true, last: true });
            shifts.push(base);
        }
        // Elementy otwarte w poprzednim wierszu ciągną się dalej.
        for &b in open.iter() {
            open_box(self, &mut extents, &mut stack, &mut frags, &mut shifts, b, x, false);
        }
        let close = |this: &Self, o: Open, frags: &mut Vec<Frag>, end: f32, last: bool| {
            let s = &this.tree.boxes[o.id].style;
            let m = this.fonts.metrics(&spec(s));
            let (border, padding, margin) = this.edges(o.id, width);
            let x0 = o.x + if o.first { margin.left } else { 0.0 };
            let x1 = end - if last { margin.right } else { 0.0 };
            let (up, down) = this.text_edges(s, &m, flipped);
            let top = o.shift - up - over(&padding) - over(&border);
            let h = up + down + padding.v() + border.v();
            frags[o.slot] = Frag::Box { owner: o.id, x: x0, y: top, w: (x1 - x0).max(0.0), h, first: o.first, last };
        };
        for (i, p) in pieces.iter().enumerate() {
            let (shift, part) = stack.last().map_or(base, |o| (o.shift, o.part));
            // Spacja też jest tekstem, ale nie ta, która kończy wiersz i znika.
            if quirks && matches!(p, Piece::Text { w, space, .. } if *w > *space || trailing == 0.0 || last_text != Some(i)) {
                let s = stack.last().map_or(&container, |o| &self.tree.boxes[o.id].style);
                let m = self.fonts.metrics(&spec(s));
                extents.grow(part, leading(s.line_height_px(m.line_height()), &m), shift);
            }
            match p {
                Piece::Text { owner, text, w, space, .. } => {
                    let mut shown = *w;
                    if Some(i) == last_text && trailing > 0.0 {
                        shown -= space;
                        if lb.mark.is_none() && self.hangs(*owner, text) {
                            let kept = self.tree.boxes[*owner].style.white_space == WhiteSpace::PreWrap;
                            let room = (lb.avail - x - shown).max(0.0);
                            let seen = if kept { space.min(room) } else { *space };
                            // Przed twardym końcem wiersza `pre-wrap` zwisa tylko tym, co się nie mieści.
                            hung = if kept && lb.last { 0.0 } else { seen };
                            shown += seen;
                        }
                    }
                    // Sąsiednie kawałki tego samego tekstu łączymy, żeby malować je jednym poleceniem.
                    let joined = match frags.last_mut() {
                        Some(Frag::Text { owner: o, x: fx, w: fw, runs: r, .. }) if o == owner && (lb.bare.is_empty() || follows(ends(r), text.ends())) => {
                            append(r, text, x - *fx);
                            *fw = x + shown - *fx;
                            true
                        }
                        _ => false,
                    };
                    // Tekst z `display: contents` ma własny styl, a nie ma pudełka.
                    let s = &self.tree.boxes[*owner].style;
                    if s.line_height == LineHeight::Normal {
                        // Zwykła wysokość wiersza mieści każdy użyty krój, także zapasowy, na przykład emoji.
                        for m in text.parts().filter_map(|p| p.0.metrics(s.font_size)) {
                            let m = m.standing_in(spec(s).stance);
                            extents.grow(part, leading(m.line_height(), &m), shift);
                        }
                    }
                    if !joined {
                        let mut runs = Vec::with_capacity(1);
                        append(&mut runs, text, 0.0);
                        frags.push(Frag::Text { owner: *owner, x, y: 0.0, w: shown, runs });
                        shifts.push((shift, part));
                    }
                    x += shown;
                }
                Piece::Open(b) => {
                    open_box(self, &mut extents, &mut stack, &mut frags, &mut shifts, *b, x, !bare(i));
                    open.push(*b);
                    if !bare(i) {
                        x += self.side(p, width);
                    }
                }
                Piece::Close(_) => {
                    if !bare(i) {
                        x += self.side(p, width);
                    }
                    if let Some(o) = stack.pop() {
                        close(self, o, &mut frags, x, !bare(i));
                    }
                    open.pop();
                }
                Piece::Atomic(b) => {
                    if self.tree.boxes[*b].clamped {
                        // Ślad po `text-overflow` z poprzedniego układu.
                        self.tree.descendants(*b).into_iter().for_each(|c| self.tree.boxes[c].clamped = false);
                    }
                    let bx = &self.tree.boxes[*b];
                    let outer = bx.h + bx.margin.v();
                    // Bez wierszy w środku linią bazową jest dolny margines.
                    let block = bx.style.display == Display::InlineBlock;
                    let own = if block && matches!(bx.widget, Widget::None | Widget::Button) { self.last_line(*b, true).or(bx.baseline.filter(|_| bx.widget == Widget::Button)) } else { bx.baseline };
                    let base = own.filter(|_| !block || !bx.style.scrolls()).map_or(if centered { outer / 2.0 } else { outer }, |v| {
                        // Te kontrolki stoją na linii bazowej dolną krawędzią, a w kolumnie znaków stojących prosto środkiem.
                        let edge = matches!(bx.widget, Widget::Check { .. } | Widget::Range { .. } | Widget::Color(_));
                        over(&bx.margin) + if edge && centered { bx.h / 2.0 } else if edge || !flipped { v } else { bx.h - v }
                    });
                    let parent_style = stack.last().map_or(&container, |o| &self.tree.boxes[o.id].style);
                    let pm = self.fonts.metrics(&spec(parent_style));
                    let va = bx.style.vertical_align.clone();
                    let margin_left = bx.margin.left;
                    let w = bx.w + bx.margin.h();
                    let own = extents.part(&va, part);
                    let s = if own == part { shift + vertical_shift(&va, parent_style, &pm, (base, outer - base), outer) } else { 0.0 };
                    extents.grow(own, (base, outer - base), s);
                    let margin_top = over(&self.tree.boxes[*b].margin);
                    let bx = &mut self.tree.boxes[*b];
                    (bx.x, bx.y) = (x + margin_left, -base + margin_top);
                    frags.push(Frag::Atomic(*b));
                    shifts.push((s, own));
                    x += w;
                }
                // Bez podanych krawędzi element wyjęty z wiersza stoi tam, gdzie stałaby jego treść.
                Piece::Absolute(b) if !lb.rtl && !self.tree.boxes[*b].style.was_block => pins.push((*b, x)),
                Piece::Float(_) | Piece::Absolute(_) | Piece::Break(_) => {}
            }
        }
        let content_end = x - hung;
        // Spacja kończąca wiersz znika razem z glifem, więc nie trafia pod podkreślenie, w tło odnośnika ani do justowania.
        if trailing > 0.0
            && let Some(Frag::Text { w, runs, .. }) = frags.iter_mut().rfind(|f| matches!(f, Frag::Text { .. }))
        {
            for r in runs.iter_mut() {
                r.glyphs.retain(|g| g.x + g.advance / 2.0 < *w);
            }
            runs.retain(|r| !r.glyphs.is_empty());
        }
        while let Some(o) = stack.pop() {
            close(self, o, &mut frags, x, false);
        }
        // Miejsce, które zostaje, przesunięcie wiersza i to, czy odstępy mają je wypełnić.
        let aligned = |content_end: f32| {
        let free = lb.avail - content_end - if lb.rtl { lb.indent } else { 0.0 };
        // Za długi wiersz wystaje po stronie, w którą biegnie pismo.
        let free = if lb.rtl { free } else { free.max(0.0) };
        let align = match container.rare.align_last.filter(|_| lb.last).unwrap_or(container.text_align) {
            TextAlign::Start => if lb.rtl { TextAlign::Right } else { TextAlign::Left },
            TextAlign::End => if lb.rtl { TextAlign::Left } else { TextAlign::Right },
            a => a,
        };
        let spread = align == TextAlign::Justify && (!lb.last || container.rare.align_last.is_some()) && free > 0.0;
        let dx = lb.left
            + match align {
                TextAlign::Center | TextAlign::WebkitCenter => free / 2.0,
                TextAlign::Right => free,
                TextAlign::Justify if lb.rtl && !spread => free,
                _ if lb.rtl => free.min(0.0),
                _ => 0.0,
            };
            (free, dx, spread)
        };
        let mut content_end = content_end;
        if let Some(mark) = &lb.mark {
            // Wielokropek należy do kontenera, nie zmienia wysokości wiersza i stoi za całą jego treścią.
            let w = mark.width();
            if !has_content {
                // Zostaje tylko wysokość wiersza kontenera, bez przerwanych elementów.
                let m = self.fonts.metrics(&spec(&container));
                extents.line = NONE;
                extents.edges.iter_mut().for_each(|e| e.1 = NONE);
                extents.grow(0, leading(container.line_height_px(m.line_height()), &m), 0.0);
            }
            let mut runs = Vec::with_capacity(1);
            append(&mut runs, mark, 0.0);
            if lb.rtl {
                for f in &mut frags {
                    match f {
                        Frag::Text { x, .. } | Frag::Box { x, .. } => *x += w,
                        Frag::Atomic(b) => self.tree.boxes[*b].x += w,
                    }
                }
            }
            let x = if lb.rtl { 0.0 } else { content_end };
            frags.push(Frag::Text { owner: id, x, y: 0.0, w, runs });
            shifts.push((0.0, 0));
            content_end += w;
        } else if !has_content {
            // Wiersz bez treści, np. same białe znaki, nie zajmuje miejsca.
            let dx = aligned(content_end).1;
            pins.into_iter().for_each(|(b, x)| self.tree.boxes[b].x = x + dx);
            return Line { y: lb.y, h: 0.0, base: 0.0, frags: Vec::new() };
        }
        if backed && let Frag::Box { x, y, w, h, .. } = &mut frags[0] {
            (*y, *w, *h) = (-root.ascent, content_end - *x, root.ascent + root.descent);
        }
        let real = |e: (f32, f32)| if e == NONE { (0.0, 0.0) } else { e };
        // Za wysoki element z `top` wydłuża wiersz w dół, a z `bottom` w górę.
        let tallest = |top: bool| extents.edges.iter().filter(|e| e.0 == top).map(|e| real(e.1)).map(|e| e.0 + e.1).fold(0.0, f32::max);
        let (up, down) = real(extents.line);
        let down = down.max(tallest(true) - up);
        let up = up.max(tallest(false) - down);
        let cut = container.ellipsis.as_deref().filter(|_| container.overflow_hidden() && content_end > lb.avail + 0.5);
        let (free, dx, spread) = aligned(content_end);
        pins.into_iter().for_each(|(b, x)| self.tree.boxes[b].x = x + dx);
        if spread {
            self.justify(&mut frags, free);
        }
        let baseline = lb.y + up;
        for (i, f) in frags.iter_mut().enumerate() {
            let (shift, part) = shifts[i];
            let base = match part {
                0 => baseline,
                p => match extents.edges[p - 1] {
                    (true, e) => lb.y + real(e).0,
                    (false, e) => lb.y + up + down - real(e).1,
                },
            };
            match f {
                Frag::Text { x, y, .. } => (*x, *y) = (*x + dx, base + shift),
                Frag::Box { x, y, .. } => (*x, *y) = (*x + dx, *y + base),
                Frag::Atomic(b) => {
                    let b = &mut self.tree.boxes[*b];
                    (b.x, b.y) = (b.x + dx, b.y + base + shift);
                }
            }
        }
        if let Some(text) = cut {
            self.ellipsize(&mut frags, text, (lb.left, lb.left + lb.avail), lb.rtl, (id, led), baseline);
        }
        if flipped {
            let sum = 2.0 * lb.y + up + down;
            for f in &mut frags {
                match f {
                    Frag::Text { y, .. } => *y = sum - *y,
                    Frag::Box { y, h, .. } => *y = sum - *y - *h,
                    Frag::Atomic(b) => {
                        let b = &mut self.tree.boxes[*b];
                        b.y = sum - b.y - b.h;
                    }
                }
            }
        }
        // Wiersze żyją tak długo jak strona, więc oddajemy miejsce wzięte na zapas.
        for f in &mut frags {
            if let Frag::Text { runs, .. } = f {
                runs.iter_mut().for_each(|r| r.glyphs.shrink_to_fit());
            }
        }
        frags.shrink_to_fit();
        Line { y: lb.y, h: up + down, base: if flipped { down } else { up }, frags }
    }

    fn justify(&mut self, frags: &mut [Frag], free: f32) {
        let texts: Vec<Vec<bool>> = frags
            .iter()
            .map(|f| match f {
                Frag::Text { owner, runs, .. } => {
                    let style = &self.tree.boxes[*owner].style;
                    let runs_of_space = self.fonts.shape(" ", &spec(style));
                    let space = runs_of_space.first().and_then(|r| r.glyphs.first()).map_or(u16::MAX, |g| g.id);
                    runs.iter().flat_map(|r| &r.glyphs).map(|g| g.id == space).collect()
                }
                _ => Vec::new(),
            })
            .collect();
        // Spacje kończące wiersz się nie liczą.
        let flat: Vec<bool> = texts.iter().flatten().copied().collect();
        let end = flat.iter().rposition(|s| !s).unwrap_or(0);
        let count = flat[..end].iter().filter(|s| **s).count();
        if count == 0 {
            return;
        }
        let step = free / count as f32;
        let (mut seen, mut shift) = (0, 0.0);
        for f in frags.iter_mut() {
            match f {
                Frag::Text { x, w, runs, .. } => {
                    let base = shift;
                    *x += base;
                    for g in runs.iter_mut().flat_map(|r| &mut r.glyphs) {
                        g.x += shift - base;
                        if seen < end && flat[seen] {
                            shift += step;
                        }
                        seen += 1;
                    }
                    *w += shift - base;
                }
                Frag::Box { x, .. } => *x += shift,
                Frag::Atomic(b) => self.tree.boxes[*b].x += shift,
            }
        }
    }

    /// Krótki napis bez własnego pudełka, na przykład wielokropek, odizolowany od reszty wiersza.
    fn phrase(&self, text: &str, style: &Style, rtl: bool) -> Slice {
        let spec = spec(style);
        if !rtl && !bidi::needed(text) {
            return Slice::from(self.fonts.shape(text, &spec));
        }
        let levels = bidi::levels(text, Some(rtl as u8));
        // Kawałki o wspólnym poziomie.
        let mut parts: Vec<(u8, String)> = Vec::new();
        for (c, &l) in text.chars().zip(&levels) {
            match parts.last_mut() {
                Some(p) if p.0 == l => p.1.push(c),
                _ => parts.push((l, c.into())),
            }
        }
        let (mut runs, mut x) = (Vec::new(), 0.0);
        for i in bidi::visual(&parts.iter().map(|p| p.0).collect::<Vec<_>>()) {
            let s = Slice::from(self.fonts.shape(&parts[i].1, &Spec { rtl: parts[i].0 % 2 == 1, ..spec }));
            append(&mut runs, &s, x);
            x += s.width();
        }
        runs.into()
    }

    /// Usuwa z końca wiersza to, przy czym nie zmieści się tekst z `text-overflow`, i dostawia ten tekst.
    fn ellipsize(&mut self, frags: &mut Vec<Frag>, text: &str, (left, right): (f32, f32), rtl: bool, (id, lead): (Id, bool), baseline: f32) {
        let s = if lead { self.tree.leads[&id][0].1.clone() } else { self.tree.boxes[id].style.clone() };
        let mark = self.phrase(text, &s, rtl);
        let w = mark.width();
        // Położenia liczymy od początku wiersza w kierunku pisma. Pierwszy znak zostaje zawsze.
        let along = |a: f32, b: f32| if rtl { (right - b, right - a) } else { (a - left, b - left) };
        let room = right - left - w + 0.05;
        let mut start = f32::MAX;
        for f in frags.iter() {
            match f {
                Frag::Text { x, runs, .. } => runs.iter().flat_map(|r| &r.glyphs).for_each(|g| start = start.min(along(x + g.x, x + g.x + g.advance).0)),
                Frag::Atomic(b) => start = start.min(along(self.tree.boxes[*b].x, self.tree.boxes[*b].x + self.tree.boxes[*b].w).0),
                Frag::Box { .. } => {}
            }
        }
        let mut end = 0.0f32;
        let mut keeps = |a: f32, b: f32| {
            let (from, to) = along(a, b);
            let kept = to <= room || from <= start;
            if kept {
                end = end.max(to);
            }
            kept
        };
        let mut hidden = Vec::new();
        for f in frags.iter_mut() {
            match f {
                Frag::Text { x, w, runs, .. } => {
                    runs.iter_mut().for_each(|r| r.glyphs.retain(|g| keeps(*x + g.x, *x + g.x + g.advance)));
                    runs.retain(|r| !r.glyphs.is_empty());
                    let first = runs.first().and_then(|r| r.glyphs.first()).map_or(0.0, |g| g.x);
                    runs.iter_mut().flat_map(|r| &mut r.glyphs).for_each(|g| g.x -= first);
                    (*x, *w) = (*x + first, runs.iter().flat_map(|r| &r.glyphs).map(|g| g.x + g.advance).fold(0.0, f32::max));
                }
                Frag::Box { x, w, .. } => {
                    let (from, to) = (x.max(left), (*x + *w).min(right));
                    (*x, *w) = if rtl { (from, (*x + *w - from).max(0.0)) } else { (*x, (to - *x).max(0.0)) };
                }
                Frag::Atomic(b) => {
                    let own = &self.tree.boxes[*b];
                    if !keeps(own.x, own.x + own.w) {
                        hidden.push(*b);
                    }
                }
            }
        }
        frags.retain(|f| !matches!(f, Frag::Text { runs, .. } if runs.is_empty()));
        hidden.into_iter().for_each(|b| self.hide(b, false, false));
        let mut runs = Vec::with_capacity(1);
        append(&mut runs, &mark, 0.0);
        frags.push(Frag::Text { owner: id, x: if rtl { right - end - w } else { left + end }, y: baseline, w, runs });
    }
}

/// Znaki sterujące, którymi `unicode-bidi` otacza treść elementu śródliniowego.
fn controls(s: &Style) -> (&'static str, &'static str) {
    match (s.rare.unicode_bidi, s.rtl) {
        (UnicodeBidi::Normal, _) => ("", ""),
        (UnicodeBidi::Embed, false) => ("\u{202A}", "\u{202C}"),
        (UnicodeBidi::Embed, true) => ("\u{202B}", "\u{202C}"),
        (UnicodeBidi::Override, false) => ("\u{202D}", "\u{202C}"),
        (UnicodeBidi::Override, true) => ("\u{202E}", "\u{202C}"),
        (UnicodeBidi::Isolate, false) => ("\u{2066}", "\u{2069}"),
        (UnicodeBidi::Isolate, true) => ("\u{2067}", "\u{2069}"),
        (UnicodeBidi::IsolateOverride, false) => ("\u{2068}\u{202D}", "\u{202C}\u{2069}"),
        (UnicodeBidi::IsolateOverride, true) => ("\u{2068}\u{202E}", "\u{202C}\u{2069}"),
        (UnicodeBidi::Plaintext, _) => ("\u{2068}", "\u{2069}"),
    }
}

const NONE: (f32, f32) = (f32::MIN, f32::MIN);

/// Ile wiersz zajmuje nad linią bazową i pod nią.
struct Extents {
    line: (f32, f32),
    /// Części z `vertical-align: top` (prawda) i `bottom`, każda względem własnej linii bazowej. Mają numery od 1.
    edges: Vec<(bool, (f32, f32))>,
}

impl Extents {
    /// Część wyrównana do krawędzi wiersza ma własny zasięg, a pozostałe należą do zasięgu rodzica.
    fn part(&mut self, va: &VAlign, parent: usize) -> usize {
        if !matches!(va, VAlign::Top | VAlign::Bottom) {
            return parent;
        }
        self.edges.push((*va == VAlign::Top, NONE));
        self.edges.len()
    }

    fn grow(&mut self, part: usize, (above, below): (f32, f32), shift: f32) {
        let e = if part == 0 { &mut self.line } else { &mut self.edges[part - 1].1 };
        *e = (e.0.max(above - shift), e.1.max(below + shift));
    }
}

/// Części tekstu, które stają poziomo w jednym miejscu kolumny: całość albo ciągi najwyżej `n` cyfr.
fn solid(text: &str, n: u8) -> Vec<std::ops::Range<usize>> {
    if n == u8::MAX {
        return vec![0..text.len()];
    }
    let digit = |i: usize| text.as_bytes().get(i).is_some_and(u8::is_ascii_digit);
    let starts = (0..text.len()).filter(|&i| digit(i) && (i == 0 || !digit(i - 1)));
    starts.map(|i| i..(i..).find(|&j| !digit(j)).unwrap()).filter(|r| r.len() <= n as usize).collect()
}

/// Miejsce na wiersz w kontenerze.
struct LineBox {
    left: f32,
    avail: f32,
    indent: f32,
    y: f32,
    last: bool,
    /// Tekst dostawiany na końcu przez `line-clamp`.
    mark: Option<Slice>,
    rtl: bool,
    /// Czy to wiersz ze stylem `::first-line`.
    lead: bool,
    /// Kawałki `Open` i `Close`, przy których element tylko przerywa się w wierszu, więc nie ma tam krawędzi.
    bare: Vec<bool>,
}

fn vertical_shift(va: &VAlign, parent: &Style, pm: &Metrics, (ascent, descent): (f32, f32), line_height: f32) -> f32 {
    match va {
        VAlign::Baseline | VAlign::Top | VAlign::Bottom => 0.0,
        // Dodatkowy piksel jak w Chromium.
        VAlign::Sub => parent.font_size / 5.0 + 1.0,
        VAlign::Super => -parent.font_size / 3.0 - 1.0,
        VAlign::Middle => (ascent - descent) / 2.0 - pm.x_height / 2.0,
        VAlign::TextTop => ascent - pm.ascent,
        VAlign::TextBottom => pm.descent - descent,
        VAlign::Len(l) => -l.resolve(line_height),
    }
}

/// Miejsce na zwykłej liście kawałków, do którego sięgają kawałki `done` z listy pierwszego wiersza.
fn resume(done: &[Piece], pending: &mut Vec<Piece>, breaks: &mut Vec<bool>, levels: &mut Vec<u8>) -> usize {
    let text = |p: &Piece| matches!(p, Piece::Text { .. });
    let mut events = done.iter().filter(|p| !text(p)).count();
    let mut i = 0;
    while events > 0 && i < pending.len() {
        events -= !text(&pending[i]) as usize;
        i += 1;
    }
    let Some(Piece::Text { owner, text, .. }) = done.last() else { return i };
    let (last, end) = (*owner, text.ends().map_or(0, |e| e.1));
    let mut met = false;
    while let Some(Piece::Text { owner, text, .. }) = pending.get(i) {
        met |= *owner == last;
        if *owner != last && met {
            break;
        }
        let ends = text.ends().filter(|_| met);
        if ends.is_some_and(|e| e.1 > end) {
            if ends.is_some_and(|e| e.0 <= end) {
                // Wiersz skończył się w środku wyrazu.
                let w: f32 = text.glyphs().filter(|g| g.cluster <= end).map(|g| g.advance).sum();
                let rtl = levels.get(i).is_some_and(|l| l % 2 == 1);
                if let Some(parts) = text.split(w + 0.01, true, rtl) {
                    cut_text(*owner, parts, i, pending, breaks, levels);
                    i += 1;
                }
            }
            break;
        }
        i += 1;
    }
    i
}

/// Najmniejszy i największy numer klastra w części wiersza.
pub fn clusters(runs: &[Run]) -> Option<(usize, usize)> {
    let (a, b) = ends(runs)?;
    Some((a.min(b) as usize, a.max(b) as usize))
}

/// Klastry pierwszego i ostatniego glifu.
fn ends(runs: &[Run]) -> Option<(u32, u32)> {
    Some((runs.first()?.glyphs.first()?.cluster, runs.last()?.glyphs.last()?.cluster))
}

/// Czy część biegnie od prawej do lewej.
pub fn backwards(runs: &[Run]) -> bool {
    ends(runs).is_some_and(|(a, b)| a > b)
}

/// Czy tekst o krańcach `b` to dalszy ciąg tekstu o krańcach `a` w tym samym kierunku.
fn follows(a: Option<(u32, u32)>, b: Option<(u32, u32)>) -> bool {
    let (Some(a), Some(b)) = (a, b) else { return false };
    a.0 <= a.1 && a.1 < b.0 && b.0 <= b.1 || a.0 >= a.1 && a.1 > b.0 && b.0 >= b.1
}

/// Położenie w poziomie miejsca przed klastrem `at`, względem początku części.
pub fn x_at(runs: &[Run], at: usize) -> f32 {
    if backwards(runs) {
        let before = runs.iter().flat_map(|r| &r.glyphs).rfind(|g| g.cluster as usize >= at);
        return before.map_or(0.0, |g| g.x + g.advance);
    }
    let mut end = 0.0;
    for g in runs.iter().flat_map(|r| &r.glyphs) {
        if g.cluster as usize >= at {
            return g.x;
        }
        end = g.x + g.advance;
    }
    end
}

/// Zastępuje kawałek `i` dwiema częściami, między którymi złamie się wiersz.
fn cut_text(owner: Id, (a, b): (Slice, Slice), i: usize, pending: &mut Vec<Piece>, breaks: &mut Vec<bool>, levels: &mut Vec<u8>) {
    let Piece::Text { space, .. } = pending[i] else { return };
    pending[i] = Piece::Text { owner, w: a.width(), text: a, space: 0.0, hyphen: 0.0 };
    pending.insert(i + 1, Piece::Text { owner, w: b.width(), text: b, space, hyphen: 0.0 });
    breaks.insert(i + 1, true);
    if !levels.is_empty() {
        levels.insert(i + 1, levels[i]);
    }
}

fn append(to: &mut Vec<Run>, from: &Slice, dx: f32) {
    let origin = from.origin();
    for (face, glyphs) in from.parts() {
        let moved = glyphs.iter().map(|g| Glyph { x: g.x - origin + dx, ..*g });
        match to.last_mut() {
            Some(l) if Rc::ptr_eq(&l.face, face) => l.glyphs.extend(moved),
            _ => to.push(Run { face: face.clone(), glyphs: moved.collect() }),
        }
    }
}
