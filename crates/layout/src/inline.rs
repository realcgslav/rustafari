//! Układanie wierszy: łamanie tekstu, wyrównanie do linii bazowej i elementy śródliniowe.

use crate::{
    bidi,
    block::{FloatRow, Floats, Layout},
    breaks,
    tree::{Edges, Id, Kind, Widget, collapses},
};
use rf_css::{
    FontUnits, Style,
    style::{Clear, Display, Emphasis, Hyphens, LineBreak, LineHeight, OverflowWrap, TextAlign, TextJustify, TextOrientation, TextTransform, UnicodeBidi, VAlign, WhiteSpace, WordBreak, WrapStyle, WritingMode},
};
use rf_dom::Quirks;
use rf_text::{Face, Fonts, Glyph, Metrics, Run, Spec, Stance};
use std::{borrow::Cow, collections::HashMap, rc::Rc};

/// Znak, na którym wolno podzielić wyraz.
const SOFT_HYPHEN: char = '\u{AD}';
/// Makes the letter next to it take its joining form.
const JOINER: char = '\u{200D}';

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

    /// Width of the text before the letter at `at`.
    fn before(&self, at: u32) -> f32 {
        self.glyphs().filter(|g| g.cluster < at).map(|g| g.advance).sum()
    }

    /// Divides the text before the letter at `at`, unless a ligature covers that place.
    fn split_at(&self, at: u32, rtl: bool) -> Option<(Slice, Slice)> {
        if !self.glyphs().any(|g| g.cluster == at) {
            return None;
        }
        let (n, all) = (self.glyphs().filter(|g| g.cluster < at).count() as u32, self.count);
        let part = |from: u32, to: u32| Slice { first: self.first + from, count: to - from, ..self.clone() };
        (n > 0).then(|| if rtl { (part(all - n, all), part(0, all - n)) } else { (part(0, n), part(n, all)) })
    }

    /// Widths of the first letter, of the widest one and of the last one, without spaces hanging behind `width`.
    /// Nothing for a single letter.
    fn units(&self, width: f32) -> Option<(f32, f32, f32)> {
        let (mut first, mut widest, mut last, mut sum) = (None, 0.0f32, 0.0, 0.0);
        let mut glyphs = self.glyphs().peekable();
        while let Some(g) = glyphs.next() {
            last += g.advance;
            if glyphs.peek().is_some_and(|n| n.cluster == g.cluster) {
                continue;
            }
            sum += last;
            widest = widest.max(last);
            if sum > width - 0.01 {
                return Some((first?, widest, last));
            }
            first.get_or_insert(last);
            last = 0.0;
        }
        None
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
        let at = if rtl { glyphs[cut - 1] } else { glyphs[cut] }.cluster.max(glyphs[cut].cluster);
        self.split_at(at, rtl)
    }
}

/// Whether a line may end between two pieces.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Gap {
    Closed,
    /// Only when nothing else fits (`word-break: break-word`, `overflow-wrap: break-word`).
    Late,
    /// The same, but it also narrows the smallest width of the content (`overflow-wrap: anywhere`).
    Loose,
    Free,
}

impl Gap {
    /// What the style allows inside a word.
    fn inside(s: &Style) -> Gap {
        match (s.overflow_wrap, s.word_break) {
            _ if !wraps(s.white_space) => Gap::Closed,
            (OverflowWrap::Anywhere, _) | (_, WordBreak::BreakWord) => Gap::Loose,
            (OverflowWrap::BreakWord, _) => Gap::Late,
            _ => Gap::Closed,
        }
    }
}

/// Text of one box running in one direction.
struct Segment {
    owner: Id,
    range: std::ops::Range<usize>,
    /// Where it starts in the text of its box.
    base: usize,
    wrap: bool,
    /// Whether a line may end before it in the middle of a word.
    loose: Gap,
    level: u8,
    /// Whether it is shaped together with the previous and the next segment.
    before: Bond,
    after: Bond,
}

/// How the shapes of letters depend on the neighbouring segment.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Bond {
    None,
    /// The font differs, but letters of a cursive script keep their joining forms.
    Joined,
    /// Kerning and ligatures reach across the boundary of the element.
    Shared,
}

#[derive(Clone)]
pub struct Pieces {
    list: Vec<Piece>,
    /// Whether a line may end before the piece of the same number.
    breaks: Vec<Gap>,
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

/// Wymiary, na których CSS opiera jednostki `ex`, `ch`, `cap`, `ic` i `lh`, oraz linia bazowa wiersza. Zastępcze proporcje są takie jak w Chromium.
pub fn font_units(fonts: &Fonts, s: &Style) -> FontUnits {
    let (spec, em) = (spec(s), s.font_size);
    let m = fonts.metrics(&spec);
    let lh = s.line_height_px(m.line_height());
    FontUnits {
        ex: if m.x_height > 0.0 { m.x_height } else { m.ascent * 0.56 },
        ch: fonts.advance('0', &spec).unwrap_or(em * 0.5),
        cap: if m.cap_height > 0.0 { m.cap_height } else { m.ascent },
        ic: fonts.advance('水', &spec).unwrap_or(em),
        lh,
        base: leading(lh, &m).0,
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

/// Whether the piece is something that stands in the line, not an edge of an element nor what left the flow.
fn in_line(p: &Piece) -> bool {
    matches!(p, Piece::Text { .. } | Piece::Atomic(_) | Piece::Break(_))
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
    loose: Gap,
}

impl Layout<'_> {
    /// Dzieli zawartość kontenera na kawałki. Wynik nie zależy od szerokości.
    /// W pudełkach zostaje tekst taki, jaki widać, bo do niego odnoszą się numery klastrów w glifach.
    fn pieces(&mut self, id: Id) -> Pieces {
        enum Ev {
            Item(Item),
            /// Kawałek, zgoda na złamanie przed nim i znaki, które ma w tekście.
            Piece(Piece, (bool, Gap), &'static str),
        }
        let mut text = String::new();
        let spared = self.spared(id);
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
        let allows = |s: &Style| (wraps(s.white_space), Gap::inside(s));
        const NEVER: (bool, Gap) = (false, Gap::Closed);
        let mut ancestors = vec![allows(&self.tree.boxes[id].style)];
        let mut common = 0;
        let mut split = false;
        let mut stack: Vec<(Id, bool)> = self.tree.boxes[id].children.iter().rev().map(|&c| (c, false)).collect();
        while let Some((c, closing)) = stack.pop() {
            let b = &self.tree.boxes[c];
            if closing {
                ancestors.pop();
                common = common.min(ancestors.len() - 1);
                events.push(Ev::Piece(Piece::Close(c), NEVER, controls(&b.style).1));
                text.push_str(controls(&b.style).1);
                continue;
            }
            if self.tree.is_out_of_flow(c) {
                events.push(Ev::Piece(Piece::Absolute(c), NEVER, ""));
                continue;
            }
            if self.tree.is_float(c) {
                events.push(Ev::Piece(Piece::Float(c), NEVER, ""));
                continue;
            }
            match &b.kind {
                Kind::Text(t) => {
                    let start = text.len();
                    let t = spared.get(&c).map_or(&**t, |&(from, to)| t.get(from..to.max(from)).unwrap_or_default());
                    self.collect_text(t, &b.style, &mut text, &mut after_space);
                    if text.len() > start {
                        noted |= b.style.rare.emphasis != Emphasis::None;
                        let (wrap, loose) = ancestors[common];
                        events.push(Ev::Item(Item { owner: c, range: start..text.len(), wrap: wrap || split, loose }));
                        // `<wbr>` works inside `<nobr>` too.
                        split = text.ends_with('\u{200B}') && wraps(b.style.white_space);
                        common = ancestors.len() - 1;
                    }
                }
                Kind::Break => {
                    text.push('\n');
                    after_space = true;
                    events.push(Ev::Piece(Piece::Break(b.style.clear), NEVER, "\n"));
                }
                Kind::Inline => {
                    events.push(Ev::Piece(Piece::Open(c), NEVER, controls(&b.style).0));
                    text.push_str(controls(&b.style).0);
                    ancestors.push(allows(&b.style));
                    stack.push((c, true));
                    stack.extend(b.children.iter().rev().map(|&k| (k, false)));
                }
                _ => {
                    text.push('\u{FFFC}');
                    after_space = false;
                    noted |= b.kind == Kind::Ruby;
                    events.push(Ev::Piece(Piece::Atomic(c), (ancestors[common].0 || std::mem::take(&mut split), ancestors[common].1), "\u{FFFC}"));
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
            // What stands behind the text belongs to the paragraph.
            levels[text.len()] = if plain { rights.last().copied().unwrap_or(rtl) } else { rtl } as u8;
        }
        let spaced = parts.iter().any(|p| p.1.rare.autospace != (false, false)).then(|| {
            // Letters standing upright in a column get no gaps.
            let along = |s: &Style| Self::combined(s).is_none() && spec(s).stance != Stance::Upright;
            breaks::autospaces(&text, &parts, along)
        });
        for ev in &events {
            if let Ev::Item(Item { owner, range, .. }) = ev
                && let Kind::Text(t) = &mut self.tree.boxes[*owner].kind
                && **t != text[range.clone()]
            {
                *t = text[range.clone()].into();
            }
        }
        // Every stretch of one direction is shaped separately.
        let level = |at: usize| levels.get(at).copied().unwrap_or(0);
        let mut segments: Vec<Segment> = Vec::new();
        let mut last: Option<usize> = None;
        for ev in &events {
            match ev {
                Ev::Item(item) => {
                    let mut start = item.range.start;
                    while start < item.range.end {
                        let end = if levels.is_empty() { None } else { text[start..item.range.end].char_indices().find(|&(i, _)| levels[start + i] != levels[start]).map(|(i, _)| start + i) };
                        let end = end.unwrap_or(item.range.end);
                        let inner = start > item.range.start;
                        let style = &self.tree.boxes[item.owner].style;
                        let (wrap, loose) = if inner { allows(style) } else { (item.wrap, item.loose) };
                        let mut before = Bond::None;
                        // Control characters of `unicode-bidi` leave a hole between the ranges.
                        if let Some(p) = last.take().filter(|_| !inner).map(|p| &mut segments[p])
                            && p.range.end == start
                            && p.level == level(start)
                        {
                            let old = &self.tree.boxes[p.owner].style;
                            let cursive = |c: Option<char>| c.is_some_and(rf_text::cursive);
                            before = if Rc::ptr_eq(old, style) || spec(old) == spec(style) {
                                if self.apart(&text[..start], &text[start..], style) { Bond::None } else { Bond::Shared }
                            } else if cursive(text[..start].chars().next_back()) && cursive(text[start..].chars().next()) {
                                Bond::Joined
                            } else {
                                Bond::None
                            };
                            p.after = before;
                        }
                        last = Some(segments.len());
                        segments.push(Segment { owner: item.owner, range: start..end, base: start - item.range.start, wrap, loose, level: level(start), before, after: Bond::None });
                        start = end;
                    }
                }
                Ev::Piece(Piece::Open(b) | Piece::Close(b), ..) => {
                    let (border, padding, margin) = self.edges(*b, 0.0);
                    let opens = matches!(ev, Ev::Piece(Piece::Open(_), ..));
                    // In text running from the right the letters meet at the other edge.
                    last = last.filter(|&p| {
                        let side = |e: Edges| if opens == segments[p].level.is_multiple_of(2) { e.left } else { e.right };
                        let level = self.tree.boxes[*b].style.vertical_align == VAlign::Baseline;
                        level && side(border) == 0.0 && side(padding) == 0.0 && side(margin) == 0.0
                    });
                }
                // What leaves the flow doesn't separate letters.
                Ev::Piece(Piece::Absolute(_) | Piece::Float(_), ..) => {}
                Ev::Piece(..) => last = None,
            }
        }
        let mut out = Pieces { list: Vec::new(), breaks: Vec::new(), levels: Vec::new(), rtl: rights, tabs: text.contains('\t'), noted };
        let mut at = lead;
        let mut rest = &segments[..];
        // Glyphs of the segments shaped together, not used yet.
        let mut shaped: std::vec::IntoIter<Vec<Run>> = Vec::new().into_iter();
        for ev in events {
            match ev {
                Ev::Item(item) => {
                    while let Some((seg, tail)) = rest.split_first().filter(|s| s.0.range.start < item.range.end) {
                        let runs = shaped.next().unwrap_or_else(|| {
                            let chain = 1 + rest.iter().take_while(|s| s.after == Bond::Shared).count();
                            shaped = self.shape_chain(&rest[..chain], &text).into_iter();
                            shaped.next().unwrap_or_default()
                        });
                        self.split_text(seg, &text, &allowed, spaced.as_deref(), runs, &mut out);
                        if !levels.is_empty() {
                            out.levels.resize(out.list.len(), seg.level);
                        }
                        rest = tail;
                    }
                    at = item.range.end;
                }
                Ev::Piece(p, (wrap, loose), own) => {
                    out.breaks.push(if wrap && allowed[at] { Gap::Free } else { loose });
                    if !levels.is_empty() {
                        // A box out of the flow runs like the text on both its sides, or else like the paragraph.
                        let before = text[..at].char_indices().next_back().map(|c| levels[c.0]);
                        let split = matches!(p, Piece::Absolute(_)) && before != Some(levels[at]);
                        out.levels.push(levels[if split { text.len() } else { at }]);
                    }
                    out.list.push(p);
                    at += own.len();
                }
            }
        }
        // Możliwość złamania przed treścią elementu przenosimy przed jego otwarcie, żeby `<a>` nie został pusty.
        for i in (1..out.list.len()).rev() {
            if out.breaks[i] > Gap::Closed && matches!(out.list[i - 1], Piece::Open(_)) {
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
        for (i, c) in src.char_indices() {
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
                    if std::mem::replace(after_space, true) || breaks::vanishes(out, &src[i..], style) {
                        continue;
                    }
                    out.push(' ');
                    continue;
                }
                c => c,
            };
            // A space at the start of a line collapses too.
            // Spaces on both sides of `<wbr>`, which is a text of this one character, collapse as if it wasn't there.
            *after_space = c == '\n' || *after_space && src == "\u{200B}";
            out.push(c);
        }
        if style.text_transform != TextTransform::NONE {
            crate::letters::change(out, from, style.text_transform, style.locale.as_deref());
        }
        if whole {
            while collapses(ws) && out.len() > from && out.ends_with(' ') {
                out.pop();
            }
            *after_space = false;
        }
    }

    /// Shapes segments that share kerning and ligatures. Every segment gets its own glyphs, numbered from its start.
    fn shape_chain(&self, chain: &[Segment], text: &str) -> Vec<Vec<Run>> {
        let (Some(first), Some(last)) = (chain.first(), chain.last()) else { return Vec::new() };
        let spec = Spec { rtl: first.level % 2 == 1, ..spec(&self.tree.boxes[first.owner].style) };
        let own = &text[first.range.start..last.range.end];
        // Behind a change of font an invisible joiner stands for the neighbouring letter.
        let (left, right) = (first.before == Bond::Joined, last.after == Bond::Joined);
        let skip = if left { JOINER.len_utf8() } else { 0 };
        let mut runs = if left || right {
            let side = |on: bool| if on { JOINER.to_string() } else { String::new() };
            self.fonts.shape(&(side(left) + own + &side(right)), &spec)
        } else {
            self.fonts.shape(own, &spec)
        };
        if let ([_], 0, false) = (chain, skip, right) {
            return vec![runs];
        }
        let start = first.range.start;
        chain
            .iter()
            .map(|s| {
                let (from, to) = ((s.range.start - start + skip) as u32, (s.range.end - start + skip) as u32);
                let mut own = Vec::new();
                for r in &mut runs {
                    let inside = || r.glyphs.iter().filter(|g| (from..to).contains(&g.cluster));
                    // Counted first: these lists live as long as the page, so they carry no spare room.
                    let mut glyphs = Vec::with_capacity(inside().count());
                    glyphs.extend(inside().map(|g| Glyph { cluster: g.cluster - from, ..*g }));
                    if !glyphs.is_empty() {
                        own.push(Run { face: r.face.clone(), glyphs });
                    }
                }
                own
            })
            .collect()
    }

    /// Divides shaped text of one direction into pieces.
    fn split_text(&self, seg: &Segment, text: &str, allowed: &[bool], spaced: Option<&[usize]>, mut runs: Vec<Run>, out: &mut Pieces) {
        let &Segment { owner, ref range, base, wrap, loose, level, .. } = seg;
        let rtl = level % 2 == 1;
        let style = &self.tree.boxes[owner].style;
        let spec = |s| Spec { rtl, ..spec(s) };
        let can_wrap = wraps(style.white_space);
        let soft = style.rare.hyphens != Hyphens::None;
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
        let spaced = self.adjust_spacing(style, text, seg, spaced, &mut runs);
        let hyphen = if soft && src.contains(SOFT_HYPHEN) { self.hyphen(style, rtl).width() } else { 0.0 };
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
        let gap = |first: bool, free: bool| if free { Gap::Free } else if first { loose } else { Gap::inside(style) };
        for (end, newline) in cuts {
            if let Some(s) = solid.iter().find(|s| s.start == from && s.end == end) {
                let over = matches!(style.rare.unicode_bidi, UnicodeBidi::Override | UnicodeBidi::IsolateOverride);
                let mut runs = self.fonts.combine(&src[from..end], &Spec { rtl: over && style.rtl, ..spec(style) });
                runs.iter_mut().flat_map(|r| &mut r.glyphs).for_each(|g| g.cluster += (s.start + base) as u32);
                let count = runs.iter().map(|r| r.glyphs.len() as u32).sum();
                out.breaks.push(gap(first, if first { wrap } else { can_wrap } && allowed[range.start + from]));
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
                } else if spaced.is_some_and(|s| s.binary_search(&(range.start + end)).is_ok()) {
                    // The gap next to an ideograph vanishes at the end of a line.
                    space = style.font_size / 8.0;
                }
                // Kawałek za złożonymi cyframi może się zaczynać tam, gdzie wiersza łamać nie wolno.
                let after = solid.iter().any(|s| s.end == from);
                out.breaks.push(gap(first, if first { wrap && allowed[range.start] } else { !after || can_wrap && allowed[range.start + from] }));
                let hyphen = if src[from..end].ends_with(SOFT_HYPHEN) { hyphen } else { 0.0 };
                out.list.push(Piece::Text { owner, w: piece.width(), text: piece, space, hyphen });
                first = false;
            }
            from = end;
            if newline {
                out.breaks.push(Gap::Closed);
                out.list.push(Piece::Break(Clear::None));
                from += 1;
                first = false;
            }
        }
    }

    /// Whether texts that meet at a space may be shaped separately, because the font doesn't kern the space
    /// with the letter beside it. Shorter texts are more often shaped already.
    fn apart(&self, before: &str, after: &str, style: &Rc<Style>) -> bool {
        let (Some(a), Some(b)) = (before.chars().next_back(), after.chars().next()) else { return true };
        if a != ' ' && b != ' ' {
            return false;
        }
        let (own, known) = &mut *self.gaps.borrow_mut();
        if !Rc::ptr_eq(own, style) {
            (*own, *known) = (style.clone(), Default::default());
        }
        let width = |s: &str| self.fonts.width(s, &spec(style));
        *known.entry((a, b)).or_insert_with(|| {
            let pair = String::from_iter([a, b]);
            let (first, second) = pair.split_at(a.len_utf8());
            (width(&pair) - width(first) - width(second)).abs() < 0.001
        })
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
        let kern = own + style.letter_gap() - g.advance;
        // Większa różnica to nie zbliżenie, tylko ligatura albo inny kształt litery.
        if kern.abs() < style.font_size / 5.0 { kern } else { 0.0 }
    }

    /// Adds spacing to glyphs. Returns places next to ideographs which get a gap, if the segment has any.
    fn adjust_spacing<'a>(&self, style: &Style, text: &str, seg: &Segment, spaced: Option<&'a [usize]>, runs: &mut [Run]) -> Option<&'a [usize]> {
        let (range, rtl) = (&seg.range, seg.level % 2 == 1);
        let src = &text[range.clone()];
        let (letters, words) = (style.letter_gap(), style.word_gap());
        let spaced = spaced.map(|s| &s[s.partition_point(|&i| i <= range.start)..s.partition_point(|&i| i <= range.end)]).filter(|s| !s.is_empty());
        if letters == 0.0 && words == 0.0 && spaced.is_none() && !src.contains(['\n', '\t']) {
            return None;
        }
        let mut shift = 0.0;
        let capitals = style.rare.variant_caps.is_some();
        // In right-to-left text the next letter stands on the left.
        let mut left = src.len();
        let mut all = runs.iter_mut().flat_map(|r| &mut r.glyphs).peekable();
        while let Some(g) = all.next() {
            g.x += shift;
            let at = g.cluster as usize;
            let next = all.peek().map_or(src.len(), |n| n.cluster as usize);
            let extra = if matches!(src.as_bytes()[at], b'\t' | b'\n') {
                g.id = u16::MAX; // Znak sterujący nie ma rysunku.
                // Szerokość tabulatora ustala `tabbed`, gdy wiadomo, w którym miejscu wiersza stoi.
                -g.advance
            } else if next == at && !(capitals && g.advance > 0.0 && all.peek().is_some_and(|n| n.advance > 0.0)) {
                // Marks stay with their letter, but "ß" written in small capitals is two letters.
                0.0
            } else {
                let c = src[at..].chars().next().unwrap_or(' ');
                let word = if matches!(c, ' ' | '\u{A0}' | '\u{1361}' | '\u{10100}' | '\u{10101}' | '\u{1039F}' | '\u{1091F}') { words } else { 0.0 };
                let end = range.start + if rtl { left } else { next };
                let gap = spaced.is_some_and(|s| s.binary_search(&end).is_ok());
                word + if letters != 0.0 && !rf_text::cursive(c) { letters } else { 0.0 } + if gap { style.font_size / 8.0 } else { 0.0 }
            };
            if next != at {
                left = at;
            }
            g.advance += extra;
            shift += extra;
        }
        spaced
    }

    /// Width of preserved spaces at the end of a piece which can't be wrapped.
    fn blank_end(&self, list: &[Piece], i: usize) -> f32 {
        let Some((src, from)) = self.text_of(list, i) else { return 0.0 };
        let Piece::Text { text, .. } = &list[i] else { return 0.0 };
        let end = (from + src.trim_end_matches(' ').len()) as u32;
        text.glyphs().filter(|g| g.cluster >= end).map(|g| g.advance).sum()
    }

    /// The part of its box's text which a piece shows, and where that part starts.
    fn text_of(&self, list: &[Piece], i: usize) -> Option<(&str, usize)> {
        let first = |p: &Piece, o: Id| if let Piece::Text { owner, text, .. } = p && *owner == o { text.ends().map(|e| e.0.min(e.1) as usize) } else { None };
        let Piece::Text { owner, .. } = &list[i] else { return None };
        let Kind::Text(src) = &self.tree.boxes[*owner].kind else { return None };
        let from = first(&list[i], *owner)?;
        let to = list.get(i + 1).and_then(|p| first(p, *owner)).filter(|&to| to > from).unwrap_or(src.len());
        let text = src.get(from..to)?;
        // The rest of the text behind a line feed belongs to other pieces.
        let line = matches!(list.get(i + 1), Some(Piece::Break(_))).then(|| text.split('\n').next()).flatten();
        Some((line.unwrap_or(text), from))
    }

    /// Places where `hyphens: auto` may divide the word around piece `i`: a piece and a position in the text of its box.
    fn divide(&self, list: &[Piece], breaks: &[Gap], i: usize) -> Vec<(usize, u32)> {
        let auto = |i: usize| match &list[i] {
            Piece::Text { owner, .. } => Some(&self.tree.boxes[*owner].style).filter(|s| s.rare.hyphens == Hyphens::Auto && s.locale.is_some() && wraps(s.white_space)),
            _ => None,
        };
        let solid = |p: &Piece| !matches!(p, Piece::Atomic(_) | Piece::Break(_));
        let apart = |k: usize| breaks[k] == Gap::Free && !list[..k].iter().rposition(|p| matches!(p, Piece::Text { .. })).and_then(|t| self.text_of(list, t)).is_some_and(|t| t.0.ends_with(SOFT_HYPHEN));
        let from = (1..=i).rev().find(|&k| apart(k) || !solid(&list[k - 1])).unwrap_or(0);
        let to = (i + 1..list.len()).find(|&k| apart(k) || !solid(&list[k])).unwrap_or(list.len());
        if !(from..to).any(|i| auto(i).is_some()) {
            return Vec::new();
        }
        let (mut word, mut places) = (String::new(), Vec::new());
        for i in from..to {
            if let Some((text, start)) = self.text_of(list, i) {
                places.push((word.len(), i, start));
                word.push_str(text);
            }
        }
        let letter = |c: char| c.is_alphabetic() || matches!(c, '\u{300}'..='\u{36F}' | '\'' | '’');
        let mut out = Vec::new();
        for part in word.split(|c| !letter(c)).filter(|p| !p.is_empty()) {
            let at = part.as_ptr() as usize - word.as_ptr() as usize;
            // The author's own hyphens rule out ours.
            if word[..at].ends_with(SOFT_HYPHEN) || word[at + part.len()..].starts_with(SOFT_HYPHEN) {
                continue;
            }
            let place = |at: usize| places[places.partition_point(|p| p.0 <= at) - 1];
            let Some(style) = auto(place(at).1) else { continue };
            for k in rf_text::hyphenate(part, style.locale.as_deref().unwrap_or_default(), style.rare.hyphen_limits) {
                let (base, piece, start) = place(at + k);
                if auto(piece).is_some() {
                    out.push((piece, (start + at + k - base) as u32));
                }
            }
        }
        out
    }

    /// The parts of piece `i` which `hyphens: auto` allows, like `Slice::units`.
    fn syllables(&self, pieces: &Pieces, i: usize) -> Option<(f32, f32, f32)> {
        let Piece::Text { owner, text, w, space, .. } = &pieces.list[i] else { return None };
        let rtl = pieces.levels.get(i).is_some_and(|l| l % 2 == 1);
        let hyphen = self.hyphen(&self.tree.boxes[*owner].style, rtl).width();
        let (mut start, mut first, mut widest) = (0.0, None, 0.0f32);
        for (_, at) in self.divide(&pieces.list, &pieces.breaks, i).into_iter().filter(|p| p.0 == i) {
            let end = text.before(at);
            widest = widest.max(end - start + hyphen);
            first.get_or_insert(end + hyphen);
            start = end;
        }
        Some((first?, widest, w - space - start))
    }

    /// The text shown where a word is divided.
    fn hyphen(&self, style: &Style, rtl: bool) -> Slice {
        let auto = || if self.fonts.advance('‐', &spec(style)).is_some() { "‐" } else { "-" };
        self.phrase(style.rare.hyphen.as_deref().unwrap_or_else(auto), style, rtl)
    }

    /// Czy odstęp na końcu wiersza wystaje za krawędź i nadal go widać. Zwykła złączona spacja po prostu znika.
    fn hangs(&self, owner: Id, text: &Slice) -> bool {
        let b = &self.tree.boxes[owner];
        let Kind::Text(src) = &b.kind else { return false };
        let last = || text.glyphs().map(|g| g.cluster as usize).max().and_then(|i| src.get(i..)?.chars().next());
        b.style.white_space == WhiteSpace::PreWrap || last().is_some_and(|c| breaks::wide_space(c) && c != '\u{1680}')
    }

    /// Kawałek tekstu, który zaczyna się w miejscu `x` wiersza, z tabulatorami sięgającymi do kolejnych kolumn.
    fn tabbed(&self, id: Id, p: &mut Piece, x: f32, rtl: bool) {
        let Piece::Text { owner, text, w, space, .. } = p else { return };
        let b = &self.tree.boxes[*owner];
        let Kind::Text(src) = &b.kind else { return };
        let tab = |g: &Glyph| src.as_bytes().get(g.cluster as usize) == Some(&b'\t');
        if !text.glyphs().any(tab) {
            return;
        }
        // The width of a space comes from the container, whatever the style of the text.
        let own = &self.tree.boxes[id].style;
        let spec = spec(own);
        let step = match b.style.rare.tab_size {
            (px, true) => px,
            (n, _) => n * (self.fonts.width(" ", &spec) + own.letter_gap() + own.word_gap()),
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
    /// How far the drawing of an initial letter reaches to the left, up, right and down from its origin, in whole pixels.
    /// It is the whole content of its box, as in Chromium.
    pub(crate) fn initial_ink(&mut self, id: Id) -> Option<[f32; 4]> {
        if self.tree.boxes[id].style.rare.letter[1] == 0.0 {
            return None;
        }
        // `text-transform` changes the letter only here.
        self.cached_pieces(id);
        let b = &self.tree.boxes[id];
        let Kind::Text(text) = &self.tree.boxes[*b.children.first()?].kind else { return None };
        let mut runs = Vec::new();
        append(&mut runs, &self.phrase(text, &b.style, b.style.rtl), 0.0);
        let mut ink = [f32::MAX, f32::MIN, f32::MIN, f32::MIN];
        for (r, g) in runs.iter().flat_map(|r| r.glyphs.iter().map(move |g| (r, g))) {
            for p in self.fonts.points(&r.face, g.id, b.style.font_size) {
                let (x, y) = (g.x + p[0], p[1] - g.y);
                ink = [ink[0].min(x), ink[1].max(y), ink[2].max(x), ink[3].max(-y)];
            }
        }
        if ink[0] == f32::MAX {
            return None;
        }
        // Rounding errors don't add a pixel.
        let up = |v: f32| (v - 0.01).ceil();
        Some([-up(-ink[0].max(0.0)), up(ink[1]), up(ink[2]), up(ink[3])])
    }

    pub(crate) fn lines_intrinsic(&mut self, id: Id) -> (f32, f32) {
        if let Some([left, _, right, _]) = self.initial_ink(id) {
            return (right - left, right - left);
        }
        let pieces = self.cached_pieces(id);
        let indent = self.tree.boxes[id].style.text_indent.resolve(0.0);
        let Some(lead) = self.lead_pieces.get(&id).cloned() else { return self.pieces_intrinsic(id, &pieces, indent) };
        // Do pierwszego wiersza trafia przynajmniej pierwsze słowo, a najwyżej wszystko przed pierwszym twardym końcem.
        let rest = |list: &[Piece]| list.iter().position(|p| matches!(p, Piece::Break(_))).map_or(list.len(), |i| i + 1);
        let word = lead.breaks.iter().enumerate().position(|(i, b)| *b == Gap::Free && lead.list[..i].iter().any(|p| matches!(p, Piece::Text { .. } | Piece::Atomic(_))));
        let word = word.unwrap_or(lead.list.len());
        self.swap_lead(id);
        let first = (self.pieces_intrinsic(id, &lead.part(0..word), indent).0, self.pieces_intrinsic(id, &lead.part(0..rest(&lead.list)), indent).1);
        self.swap_lead(id);
        let min = self.pieces_intrinsic(id, &pieces, 0.0).0;
        let max = self.pieces_intrinsic(id, &pieces.part(rest(&pieces.list)..pieces.list.len()), 0.0).1;
        (min.max(first.0), max.max(first.1))
    }

    fn pieces_intrinsic(&mut self, id: Id, pieces: &Pieces, indent: f32) -> (f32, f32) {
        // Indent of the first line, of lines after a forced break and of the others.
        let (hanging, each) = self.tree.boxes[id].style.rare.indent_rule;
        let pick = |starts: bool| if starts != hanging { indent } else { 0.0 };
        let (first, forced, soft) = (pick(true), pick(each), pick(false));
        let (mut min, mut max): (f32, f32) = (0.0, 0.0);
        let (mut word, mut line, mut space) = (first, first, 0.0f32);
        let (mut floats, mut row) = (0.0f32, FloatRow::default());
        // Spacja po słowie liczy się do minimum dopiero wtedy, gdy nie wolno za nią złamać wiersza.
        let mut hanging = 0.0f32;
        for (i, (p, &gap)) in pieces.list.iter().zip(&pieces.breaks).enumerate() {
            // Przed pierwszym kawałkiem nie ma czego łamać, a `word` niesie już wcięcie.
            if gap >= Gap::Loose && i > 0 {
                min = min.max(word);
                (word, hanging) = (soft, 0.0);
            }
            let mut wide = None;
            if pieces.tabs {
                let p = wide.insert(p.clone());
                self.tabbed(id, p, line, pieces.levels.get(i).is_some_and(|l| l % 2 == 1));
            }
            let p = wide.as_ref().unwrap_or(p);
            let (mn, mx, sp) = match p {
                Piece::Text { owner, text, w, space, hyphen } => {
                    let style = &self.tree.boxes[*owner].style;
                    let units = if Gap::inside(style) == Gap::Loose {
                        text.units(w - space)
                    } else if style.rare.hyphens == Hyphens::Auto {
                        self.syllables(pieces, i)
                    } else {
                        None
                    };
                    // A word that may be divided anywhere is as wide as its widest part.
                    if let Some((start, widest, end)) = units {
                        min = min.max(word + hanging + start).max(widest + soft);
                        (word, hanging) = (soft, 0.0);
                        (end, *w, Some(*space))
                    } else {
                        (w - space + hyphen, *w, Some(*space))
                    }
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
                    (line, word, space, hanging) = (forced, forced, 0.0, 0.0);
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
        // A raised initial letter reaches above the first line.
        let letter = pieces.list.iter().find_map(|p| if let Piece::Float(b) = p { Some(self.tree.boxes[*b].style.rare.letter).filter(|l| l[1] > 0.0) } else { None });
        // The next paragraph with such a letter begins below the previous letter.
        let above = letter.map_or(0.0, |_| (floats.under_letters(if style.rtl { rf_css::style::Float::Right } else { rf_css::style::Float::Left }) - origin.1).max(0.0));
        let (mut i, mut y) = (0, letter.filter(|_| !self.trim).map_or(0.0, |l| l[2]) + above);
        let Pieces { list: mut pending, mut breaks, mut levels, .. } = Pieces::clone(lead.as_ref().unwrap_or(&pieces));
        let trim = std::mem::take(&mut self.trim);
        // Wysokość do punktu ucięcia. Dalsze wiersze wyznaczają już tylko położenie tego, co wyjęte z przepływu.
        let mut kept = None;
        let (mut first, mut paragraph) = (true, 0);
        let mut paragraph_start = true;
        let mut higher = None;
        let mut even = None;
        'lines: while i < pending.len() {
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
            let reserve = self.reserve(mark.as_ref().map_or(0.0, Slice::width));
            // Założona wysokość wiersza. Gdy wyższy wiersz trafia na węższe miejsce, układamy go jeszcze raz.
            let (tall, again, locked) = higher.take().unwrap_or((min_line, false, false));
            let start = (floats.len(), open.clone());
            let (mut left, mut right) = floats.wrap(origin.1 + y, tall, origin.0, origin.0 + width);
            let (hanging, each) = style.rare.indent_rule;
            let indent = if (first || each && paragraph_start) != hanging && !(first && letter.is_some()) { style.text_indent.resolve(width) } else { 0.0 };
            let mut x = indent;
            let line_start = i;
            let mut last_break: Option<usize> = None;
            // The first place where the word may be divided, but the hyphen sticks out.
            let mut tight: Option<usize> = None;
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
                if breaks[i] == Gap::Free && content {
                    let mark = pending[line_start..i].iter().rev().find(|p| in_line(p));
                    if matches!(mark, Some(Piece::Text { hyphen, .. }) if !room(*hyphen)) {
                        tight.get_or_insert(i);
                    } else {
                        last_break = Some(i);
                    }
                }
                if pieces.tabs {
                    // Kolumny liczą się od krawędzi treści, a nie od elementu pływającego.
                    let start = if levels.first().is_some_and(|l| l % 2 == 1) { origin.0 + width - right } else { left - origin.0 };
                    self.tabbed(id, &mut pending[i], x + start, levels.get(i).is_some_and(|l| l % 2 == 1));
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
                        // Without any text the box stands in its parent as among blocks.
                        let alone = pieces.list.iter().all(|p| matches!(p, Piece::Absolute(_) | Piece::Float(_)));
                        let was_block = self.tree.boxes[*b].style.was_block;
                        let room = match (alone, was_block) {
                            (true, block) => block.then_some((width, 0.0)),
                            _ => {
                                let mut closed = 0;
                                let holder = pending[..i].iter().rev().find_map(|p| match p {
                                    Piece::Close(_) => { closed += 1; None }
                                    Piece::Open(_) if closed > 0 => { closed -= 1; None }
                                    Piece::Open(b) => Some(*b),
                                    _ => None,
                                });
                                let s = &self.tree.boxes[holder.unwrap_or(id)].style;
                                Some((0.0, s.line_height_px(self.fonts.metrics(&spec(s)).line_height())))
                            }
                        };
                        // Among letters written from the left it begins where it stands in the line.
                        let mirrored = style.rtl && (was_block || levels.get(i).is_none_or(|l| l % 2 == 1));
                        let aligned = self.lean(id, *b, room, mirrored);
                        let own = &mut self.tree.boxes[*b];
                        (own.x, own.y) = (if style.rtl { right - origin.0 - x } else { left - origin.0 + x }, y);
                        if was_block {
                            own.x = if style.rtl && !(alone && aligned) { width } else { 0.0 };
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
                // Floats before the text are already in place here.
                let (narrow, limit) = *even.get_or_insert_with(|| self.even(id, &pieces, floats, origin, width, height));
                let avail = right - left - if lines.len() >= narrow { width - limit } else { 0.0 } - reserve;
                // Margines na błąd zaokrągleń, żeby tekst nie łamał się we własnej szerokości.
                trailing = match pending[i] {
                    Piece::Open(_) | Piece::Close(_) => trailing,
                    // Consecutive spaces hang together.
                    Piece::Text { w, space, .. } if space > 0.0 && w <= space + 0.01 => trailing,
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
                    let starts = |from: usize| (from..=i).rev().scan(x + w, |end, k| {
                        *end -= match &pending[k] {
                            Piece::Text { w, .. } => *w,
                            Piece::Atomic(b) => self.tree.boxes[*b].w + self.tree.boxes[*b].margin.h(),
                            p => self.side(p, width),
                        };
                        Some((k, *end))
                    });
                    let backward = |k: usize| levels.get(k).is_some_and(|l| l % 2 == 1);
                    let points = if broken || mark.is_some() { Vec::new() } else { self.divide(&pending, &breaks, i) };
                    if !points.is_empty() {
                        // The last syllable which fits together with a hyphen. Without any other break the first one, even if it doesn't.
                        let from = last_break.unwrap_or(line_start);
                        let place = |p: &(usize, u32)| {
                            let (k, start) = starts(from).find(|s| s.0 == p.0)?;
                            let Piece::Text { owner, text, .. } = &pending[k] else { return None };
                            let mark = self.hyphen(&self.tree.boxes[*owner].style, backward(k)).width();
                            let end = start + text.before(p.1) + mark;
                            let fits = end <= avail + 0.01;
                            if let Some(parts) = text.split_at(p.1, backward(k)) {
                                return Some((k, Some(parts), mark, fits));
                            }
                            // Between elements: what closes stays with the first part.
                            let before = pending[from..k].iter().rposition(|p| matches!(p, Piece::Text { .. })).filter(|_| text.before(p.1) == 0.0)? + from;
                            let k = (before + 1..k).find(|&k| !matches!(pending[k], Piece::Close(_))).unwrap_or(k);
                            Some((k, None, mark, fits))
                        };
                        let fits = points.iter().rev().filter_map(place).find(|p| p.3);
                        let loose = (line_start..=i).any(|k| breaks[k] > Gap::Closed && k > line_start || matches!(&pending[k], Piece::Text { owner, .. } if Gap::inside(&self.tree.boxes[*owner].style) > Gap::Closed));
                        let beside = !content && (left > origin.0 || right < origin.0 + width);
                        if let Some((k, parts, mark, _)) = fits.or_else(|| points.iter().filter_map(place).next().filter(|_| last_break.is_none() && tight.is_none() && !loose && !beside)) {
                            i = k;
                            if let Some(parts) = parts {
                                cut_text(parts, mark, k, &mut pending, &mut breaks, &mut levels);
                                i += 1;
                            } else {
                                breaks[k] = Gap::Free;
                                if let Some(Piece::Text { hyphen, .. }) = pending[..k].iter_mut().rfind(|p| matches!(p, Piece::Text { .. })) {
                                    *hyphen = mark;
                                }
                            }
                            break;
                        }
                    }
                    if let Some(b) = last_break {
                        i = b;
                        break;
                    }
                    // Without a proper break any place between letters will do, if the style allows it: the last one that fits.
                    let inside = |k: usize, room: f32, force: bool| {
                        let Piece::Text { owner, text, .. } = &pending[k] else { return None };
                        (Gap::inside(&self.tree.boxes[*owner].style) > Gap::Closed).then(|| text.split(room, force, backward(k)))?
                    };
                    let mut spot = None;
                    for (k, start) in starts(line_start) {
                        let whole = if let Piece::Text { w, .. } = &pending[k] { *w } else { 0.0 };
                        let room = if k < i { (avail - start).min(whole - 0.02) } else { avail - start };
                        if let Some(parts) = inside(k, room, false) {
                            spot = Some((k, Some(parts)));
                            break;
                        }
                        let content = pending[line_start..k].iter().any(|p| matches!(p, Piece::Text { .. } | Piece::Atomic(_)));
                        if breaks[k] > Gap::Closed && content && start <= avail + 0.01 {
                            spot = Some((k, None));
                            break;
                        }
                    }
                    let part = spot;
                    let beside = left > origin.0 || right < origin.0 + width;
                    if tight.is_some() && part.is_none() && mark.is_none() && beside && floats.len() == start.0
                        && let Some(next) = floats.next_room(origin.1 + y)
                    {
                        // There may be room for the hyphen below the float.
                        (i, y) = (line_start, next - origin.1);
                        continue 'lines;
                    }
                    if !content && part.is_none() && (space > 0.0 || over > self.blank_end(&pending, i)) && wraps(style.white_space) && (mark.is_none() || over > reserve) && (left > origin.0 || right < origin.0 + width) {
                        // Not even a piece of a word fits beside the floats, so the line goes below them. In a block that never
                        // breaks its lines the text stays beside, as in Chrome. The list of messages in Gmail counts on it.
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
                        if let Piece::Text { text, .. } = &pending[i]
                            && let Some(parts) = text.split(avail - from, false, levels.get(i).is_some_and(|l| l % 2 == 1))
                        {
                            cut_text(parts, 0.0, i, &mut pending, &mut breaks, &mut levels);
                            i += 1;
                        }
                        break;
                    }
                    let part = part.or_else(|| tight.map(|b| (b, None))).or_else(|| inside(i, avail - x, !content).map(|p| (i, Some(p))));
                    if let Some((k, parts)) = part {
                        i = k;
                        if let Some(parts) = parts {
                            cut_text(parts, 0.0, k, &mut pending, &mut breaks, &mut levels);
                            i += 1;
                        }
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
            // A divided word gets a visible hyphen.
            let tail = shown.iter().rposition(in_line);
            if !forced && !broken && end < pending.len()
                && let Some(at) = tail.filter(|&t| matches!(shown[t], Piece::Text { hyphen, .. } if hyphen > 0.0))
            {
                let right = levels.get(line_start + at).is_some_and(|l| l % 2 == 1);
                if let Piece::Text { owner, text, w, hyphen, .. } = &mut shown.to_mut()[at] {
                    let mut mark = self.hyphen(&self.tree.boxes[*owner].style, right);
                    // The hyphen belongs to the last letter.
                    let last = text.ends().map_or(0, |e| e.0.max(e.1));
                    Rc::make_mut(&mut mark.runs).iter_mut().flat_map(|r| &mut r.glyphs).for_each(|g| g.cluster = last);
                    let mut runs = Vec::new();
                    let (a, b, first) = if right { (&mark, &*text, *hyphen) } else { (&*text, &mark, *w) };
                    append(&mut runs, a, 0.0);
                    append(&mut runs, b, first);
                    *text = runs.into();
                    *w += *hyphen;
                }
            }
            let last = end >= pending.len() || forced;
            if floats.shaped(origin.1 + y, tall) {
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
                let below = floats.clear(cleared, origin.1 + y) - origin.1;
                self.broken = (id, below);
                y = y.max(below);
            }
            first = false;
            paragraph_start = forced;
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
        if let Some([left, top, _, bottom]) = self.initial_ink(id) {
            for l in &mut lines {
                l.shift(&mut self.tree.boxes, -left, top - l.y - l.base);
                (l.y, l.h, l.base) = (0.0, top + bottom, top);
            }
            y = top + bottom;
        }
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
        if !(balance || style.rare.wrap_style == WrapStyle::Pretty) || !wraps(style.white_space) {
            return NONE;
        }
        // Beside floats lines differ in width. Their height is a guess.
        let tall = style.line_height_px(self.fonts.metrics(&spec(&style)).line_height());
        let bands: Vec<f32> = if floats.next_edge(origin.1).is_some() {
            (0..10).map(|i| floats.wrap(origin.1 + i as f32 * tall, tall, origin.0, origin.0 + width)).map(|b| width - (b.1 - b.0)).collect()
        } else {
            Vec::new()
        };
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
            let can = can == Gap::Free;
            units.push(match p {
                Piece::Text { w, space, .. } => (*w, *space, can),
                Piece::Open(_) | Piece::Close(_) => (self.side(p, width), 0.0, can),
                Piece::Atomic(b) => {
                    self.layout_atomic(*b, width, height);
                    let b = &self.tree.boxes[*b];
                    (b.w + b.margin.h(), 0.0, can)
                }
                Piece::Absolute(_) => (0.0, 0.0, can),
                // Floats before the text are among `floats`.
                Piece::Float(_) if units.iter().all(|u| u.0 == 0.0) => (0.0, 0.0, can),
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
                let avail = if out.len() > from { limit } else { width } - bands.get(out.len() - 1).copied().unwrap_or(0.0) - if Some(out.len()) == kept { reserve } else { 0.0 };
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
        // `pretty` moves only the end of a paragraph, and only when a single word is left in the last line.
        let alone = |l: &[(usize, f32)]| l.last().is_some_and(|&(at, _)| !units[at + 1..].iter().any(|u| u.2));
        let from = n.saturating_sub(4);
        let (mut l, mut found) = (natural, NONE);
        for _ in 0..8 {
            if !alone(&l) {
                return found;
            }
            // The limit holds for the last line as well, which may be the longest one.
            let limit = l[from..n - 1].iter().map(|l| l.1).fold(0.0, f32::max) - 0.5;
            match lines(from, limit).filter(|l| l.len() == n) {
                Some(next) => (l, found) = (next, (from, limit)),
                None => break,
            }
        }
        NONE
    }

    /// Szerokość od kawałka `from` do najbliższego miejsca, w którym wolno złamać wiersz, bez odstępu na końcu,
    /// i numer kawałka za tym miejscem.
    fn unbroken(&self, pieces: &[Piece], breaks: &[Gap], from: usize, width: f32) -> (f32, usize) {
        let (mut sum, mut trailing, mut i) = (0.0, 0.0, from);
        while i < pieces.len() && breaks[i] != Gap::Free {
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
                // Its static position is a place in the line.
                Piece::Absolute(b) if !self.tree.boxes[*b].style.was_block => leaves.push(Leaf { piece: Some(p.clone()), level, boxes: open.clone() }),
                Piece::Float(_) | Piece::Absolute(_) | Piece::Break(_) => {}
            }
        }
        // Spaces at the end of the line stand at its end, whatever the direction of the text before them. Collapsible ones vanish.
        let mut hanging: Vec<usize> = Vec::new();
        let mut end = leaves.len();
        while let Some(i) = leaves[..end].iter().rposition(|l| l.piece.as_ref().is_some_and(|p| !matches!(p, Piece::Absolute(_)))) {
            end = i;
            let leaf = &mut leaves[i];
            let Some(Piece::Text { owner, text, w, space, .. }) = &mut leaf.piece else { break };
            if *space <= 0.0 {
                break;
            }
            let hangs = self.hangs(*owner, text);
            let right = leaf.level.is_multiple_of(2);
            let edge = if right { *w - *space } else { *space };
            let count = text.glyphs().filter(|g| g.x - text.origin() < edge - 0.01).count() as u32;
            let (mut kept, mut gone) = (text.clone(), text.clone());
            let (head, tail) = if right { (&mut kept, &mut gone) } else { (&mut gone, &mut kept) };
            head.count = count;
            (tail.first, tail.count) = (text.first + count, text.count - count);
            let whole = *w <= *space + 0.01;
            let blank = Piece::Text { owner: *owner, text: gone, w: *space, space: *space, hyphen: 0.0 };
            if whole {
                if hangs {
                    leaf.level = rtl as u8;
                    hanging.push(i);
                } else {
                    (*text, *w, *space) = (kept, 0.0, 0.0);
                }
                continue;
            }
            (*text, *w, *space) = (kept, *w - *space, 0.0);
            if hangs {
                let boxes = leaf.boxes.clone();
                leaves.insert(i + 1, Leaf { piece: Some(blank), level: rtl as u8, boxes });
                hanging.iter_mut().for_each(|h| *h += 1);
                hanging.push(i + 1);
                marks.iter_mut().filter(|m| m.0 > i).for_each(|m| m.0 += 1);
                starts.values_mut().filter(|v| **v > i).for_each(|v| *v += 1);
                ends.values_mut().filter(|v| **v >= i).for_each(|v| *v += 1);
            }
            break;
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
                    && !hanging.contains(&l)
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
        // Spaces which end the line. In a line running from the right they come first.
        let blank = |p: &Piece| match p {
            Piece::Text { w, space, .. } if *space > 0.0 => Some(*w <= *space + 0.01),
            Piece::Text { .. } | Piece::Atomic(_) => Some(false),
            _ => None,
        };
        let head = if lb.rtl && !lb.bare.is_empty() { pieces.iter().position(|p| blank(p) == Some(false)).unwrap_or(pieces.len()) } else { 0 };
        let mut tail = pieces.len();
        for (i, p) in pieces.iter().enumerate().rev() {
            if matches!(p, Piece::Text { space, .. } if *space > 0.0) {
                tail = i;
            }
            if blank(p) == Some(false) {
                break;
            }
        }
        let ending = |i: usize| i < head || i >= tail && head == 0;
        // The first part which lost its spaces.
        let mut trimmed = usize::MAX;
        // How far spaces may hang before the start of the content.
        let mut limit = f32::MAX;
        if head > 0 {
            let width = |p: &Piece| match p {
                Piece::Text { w, .. } => *w,
                Piece::Atomic(b) => self.tree.boxes[*b].w + self.tree.boxes[*b].margin.h(),
                p => self.side(p, width),
            };
            let rest: f32 = pieces[head..].iter().map(width).sum();
            let spaces: f32 = pieces[..head].iter().filter_map(|p| if let Piece::Text { w, .. } = p { Some(*w) } else { None }).sum();
            // Spaces before a forced break take up the free room and only the excess hangs.
            let free = (lb.avail - rest - lb.indent).max(0.0);
            let (room, over) = if lb.last { (free, 0.0) } else { (0.0, free) };
            (x, limit) = (-(spaces - room).max(0.0), over);
        }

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
            if quirks && matches!(p, Piece::Text { w, space, .. } if *w > *space || !ending(i)) {
                let s = stack.last().map_or(&container, |o| &self.tree.boxes[o.id].style);
                let m = self.fonts.metrics(&spec(s));
                extents.grow(part, leading(s.line_height_px(m.line_height()), &m), shift);
            }
            match p {
                Piece::Text { owner, text, w, space, .. } => {
                    let mut shown = *w;
                    if head == 0 && ending(i) && *space > 0.0 {
                        shown -= space;
                        if lb.mark.is_none() && self.hangs(*owner, text) {
                            let kept = self.tree.boxes[*owner].style.white_space == WhiteSpace::PreWrap;
                            let room = (lb.avail - x - shown).max(0.0);
                            let seen = if kept { space.min(room) } else { *space };
                            // Przed twardym końcem wiersza `pre-wrap` zwisa tylko tym, co się nie mieści.
                            hung += if kept && lb.last { 0.0 } else { seen };
                            shown += seen;
                        }
                    }
                    if shown < *w {
                        trimmed = trimmed.min(frags.len().saturating_sub(matches!(frags.last(), Some(Frag::Text { owner: o, .. }) if o == owner) as usize));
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
                    if self.tree.boxes[*b].clamped && !self.tree.boxes[id].clamped {
                        // What `text-overflow` hid in the previous layout. In a hidden box everything stays hidden.
                        self.show(*b);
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
                Piece::Absolute(b) if !self.tree.boxes[*b].style.was_block => pins.push((*b, x)),
                Piece::Float(_) | Piece::Absolute(_) | Piece::Break(_) => {}
            }
        }
        let content_end = x - hung;
        // Spacja kończąca wiersz znika razem z glifem, więc nie trafia pod podkreślenie, w tło odnośnika ani do justowania.
        for f in frags.iter_mut().skip(trimmed) {
            if let Frag::Text { w, runs, .. } = f {
                runs.iter_mut().for_each(|r| r.glyphs.retain(|g| g.x + g.advance / 2.0 < *w));
                runs.retain(|r| !r.glyphs.is_empty());
            }
        }
        while let Some(o) = stack.pop() {
            close(self, o, &mut frags, x, false);
        }
        // What hangs outside the container isn't there: it would only make the container scroll.
        for f in frags.iter_mut() {
            match f {
                Frag::Text { x, w, runs, .. } if *x < -limit => {
                    let gone = (-limit - *x).min(*w);
                    runs.iter_mut().for_each(|r| r.glyphs.retain(|g| g.x + g.advance / 2.0 > gone));
                    runs.retain(|r| !r.glyphs.is_empty());
                    runs.iter_mut().flat_map(|r| &mut r.glyphs).for_each(|g| g.x -= gone);
                    (*x, *w) = (*x + gone, *w - gone);
                }
                Frag::Box { x, w, .. } if *x < -limit => {
                    let gone = (-limit - *x).min(*w);
                    (*x, *w) = (*x + gone, *w - gone);
                }
                _ => {}
            }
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
        // An ellipsis for which no room was left takes the place of the last letters.
        let tight = lb.mark.as_ref().is_some_and(|m| has_content && content_end + m.width() > lb.avail + 0.05 && self.reserve(1.0) == 0.0);
        if let Some(mark) = lb.mark.as_ref().filter(|_| !tight) {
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
            // In text running from the right the boxes already stand at its start.
            pins.into_iter().filter(|_| !lb.rtl).for_each(|(b, x)| self.tree.boxes[b].x = x + dx);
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
        let cut = if tight { container.rare.block_ellipsis.as_deref() } else { container.ellipsis.as_deref().filter(|_| container.overflow_hidden() && content_end > lb.avail + 0.5) };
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
            self.ellipsize(&mut frags, text, (lb.left, lb.left + lb.avail), lb.rtl, (id, led), baseline, tight);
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

    /// Spreads `free` room between the words or letters of a line.
    fn justify(&mut self, frags: &mut [Frag], free: f32) {
        /// Whether a glyph begins another letter.
        fn letters<'a>(runs: impl Iterator<Item = &'a Glyph>) -> impl Iterator<Item = (bool, u32)> {
            let mut last = None;
            runs.map(move |g| (last.replace(g.cluster) != Some(g.cluster), g.cluster))
        }
        const BLANK: [char; 2] = [' ', '\u{A0}'];
        let mut units: Vec<(char, TextJustify)> = Vec::new();
        for f in frags.iter() {
            match f {
                Frag::Text { owner, runs, .. } => {
                    let b = &self.tree.boxes[*owner];
                    let Kind::Text(src) = &b.kind else { continue };
                    let at = |c: u32| src.get(c as usize..).and_then(|s| s.chars().next()).unwrap_or(' ');
                    units.extend(letters(runs.iter().flat_map(|r| &r.glyphs)).filter(|l| l.0).map(|l| (at(l.1), b.style.rare.justify)));
                }
                Frag::Atomic(b) => units.push(('\u{FFFC}', self.tree.boxes[*b].style.rare.justify)),
                Frag::Box { .. } => {}
            }
        }
        // Spaces at the edges don't grow, and neither does anything before a tab.
        let blank = |u: &(char, TextJustify)| BLANK.contains(&u.0);
        let from = units.iter().rposition(|u| u.0 == '\t').map_or(0, |i| i + 1);
        let from = from + units[from..].iter().take_while(|u| blank(u)).count();
        let to = units.iter().rposition(|u| !blank(u)).unwrap_or(0);
        let grows = |i: usize| {
            let (Some(a), Some(b)) = (units.get(i), units.get(i + 1)) else { return false };
            let ideograph = |u: &(char, TextJustify)| u.1 == TextJustify::Auto && rf_text::broad(u.0);
            i >= from && i < to && match (a.1, b.1) {
                _ if (a.0, b.0) == ('\u{FFFC}', '\u{FFFC}') => false,
                (TextJustify::None, _) => false,
                _ if blank(a) => true,
                (_, TextJustify::None) => false,
                (TextJustify::InterCharacter, TextJustify::InterCharacter) => !rf_text::cursive(a.0) && !rf_text::cursive(b.0),
                _ => ideograph(a) || ideograph(b) && !blank(a),
            }
        };
        let count = (0..units.len()).filter(|&i| grows(i)).count();
        if count == 0 {
            return;
        }
        let step = free / count as f32;
        // The number of the current letter, counted from one.
        let (mut seen, mut shift) = (0, 0.0);
        let next = |seen: &mut usize| {
            let grow = *seen > 0 && grows(*seen - 1);
            *seen += 1;
            if grow { step } else { 0.0 }
        };
        // Where each letter stood and how far it moved. Borders of elements move with the letters next to them.
        let mut moves: Vec<(f32, f32)> = Vec::new();
        for f in frags.iter_mut() {
            match f {
                Frag::Text { x, w, runs, .. } => {
                    let marks: Vec<bool> = letters(runs.iter().flat_map(|r| &r.glyphs)).map(|l| l.0).collect();
                    let mut base = None;
                    for (g, starts) in runs.iter_mut().flat_map(|r| &mut r.glyphs).zip(marks) {
                        if starts {
                            shift += next(&mut seen);
                            moves.push((*x + g.x, shift));
                        }
                        g.x += shift - *base.get_or_insert(shift);
                    }
                    let base = base.unwrap_or(shift);
                    *x += base;
                    *w += shift - base;
                }
                Frag::Box { .. } => {}
                Frag::Atomic(b) => {
                    shift += next(&mut seen);
                    moves.push((self.tree.boxes[*b].x - self.tree.boxes[*b].margin.left, shift));
                    self.tree.boxes[*b].x += shift;
                }
            }
        }
        for f in frags.iter_mut() {
            if let Frag::Box { x, w, .. } = f {
                let start = moves.get(moves.partition_point(|m| m.0 < *x - 0.01)).map_or(shift, |m| m.1);
                let end = moves[..moves.partition_point(|m| m.0 < *x + *w - 0.01)].last().map_or(0.0, |m| m.1);
                (*x, *w) = (*x + start, *w + (end - start).max(0.0));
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
    fn ellipsize(&mut self, frags: &mut Vec<Frag>, text: &str, (left, right): (f32, f32), rtl: bool, (id, lead): (Id, bool), baseline: f32, tight: bool) {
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
        // The ellipsis of clamped lines stands right after the last word.
        let blank = self.phrase(" ", &s, rtl).glyphs().next().map(|g| g.id).filter(|_| tight && !rtl);
        while let Some(Frag::Text { w, runs, .. }) = frags.last_mut()
            && let Some(r) = runs.last_mut().filter(|r| r.glyphs.len() > 1 && r.glyphs.last().map(|g| g.id) == blank)
        {
            let gone = r.glyphs.pop().map_or(0.0, |g| g.advance);
            (*w, end) = (*w - gone, end - gone);
        }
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
fn resume(done: &[Piece], pending: &mut Vec<Piece>, breaks: &mut Vec<Gap>, levels: &mut Vec<u8>) -> usize {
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
                    cut_text(parts, 0.0, i, pending, breaks, levels);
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

/// Where the bytes `from..to` of a text begin and end in its part `runs` of width `w`, from the left. Nothing when they are elsewhere.
pub fn stretch(runs: &[Run], w: f32, from: usize, to: usize) -> Option<(f32, f32)> {
    let (start, end) = clusters(runs).unwrap_or_default();
    if from > end || to <= start {
        return None;
    }
    let a = x_at(runs, from);
    let b = if to > end && !backwards(runs) { w } else { x_at(runs, to) };
    Some((a.min(b), a.max(b)))
}

/// Zastępuje kawałek `i` dwiema częściami, między którymi złamie się wiersz.
/// `mark` is the width of the hyphen shown between them.
fn cut_text((a, b): (Slice, Slice), mark: f32, i: usize, pending: &mut Vec<Piece>, breaks: &mut Vec<Gap>, levels: &mut Vec<u8>) {
    let Piece::Text { owner, space, hyphen, .. } = pending[i] else { return };
    pending[i] = Piece::Text { owner, w: a.width(), text: a, space: 0.0, hyphen: mark };
    pending.insert(i + 1, Piece::Text { owner, w: b.width(), text: b, space, hyphen });
    breaks.insert(i + 1, Gap::Free);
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
