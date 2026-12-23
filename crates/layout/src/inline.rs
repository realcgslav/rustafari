//! Układanie wierszy: łamanie tekstu, wyrównanie do linii bazowej i elementy śródliniowe.

use crate::{
    block::{Floats, Layout},
    tree::{Edges, Id, Kind, collapses},
};
use rf_css::{
    FontUnits, Style,
    style::{Display, LineHeight, OverflowWrap, TextAlign, TextTransform, VAlign, WhiteSpace, WordBreak, WrapStyle},
};
use rf_text::{Fonts, Metrics, Run, Spec};
use swash::text::{analyze, cluster::Boundary};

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
    Text { owner: Id, runs: Vec<Run>, w: f32, space: f32, hyphen: f32 },
    Open(Id),
    Close(Id),
    Atomic(Id),
    Float(Id),
    Absolute(Id),
    Break,
}

#[derive(Clone)]
pub struct Pieces {
    list: Vec<Piece>,
    /// Czy przed kawałkiem o tym numerze wolno złamać wiersz.
    breaks: Vec<bool>,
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
        synthesis: s.rare.synthesis,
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
            Piece(Piece, bool),
        }
        let mut text = String::new();
        let mut events: Vec<Ev> = Vec::new();
        // Spacja na początku wiersza i po innej spacji znika.
        let mut after_space = true;
        // O łamaniu między dwoma znakami decyduje `white-space` ich najbliższego wspólnego przodka.
        let mut ancestors = vec![wraps(self.tree.boxes[id].style.white_space)];
        let mut common = 0;
        let mut stack: Vec<(Id, bool)> = self.tree.boxes[id].children.iter().rev().map(|&c| (c, false)).collect();
        while let Some((c, closing)) = stack.pop() {
            let b = &self.tree.boxes[c];
            if closing {
                ancestors.pop();
                common = common.min(ancestors.len() - 1);
                events.push(Ev::Piece(Piece::Close(c), false));
                continue;
            }
            if self.tree.is_out_of_flow(c) {
                events.push(Ev::Piece(Piece::Absolute(c), false));
                continue;
            }
            if self.tree.is_float(c) {
                events.push(Ev::Piece(Piece::Float(c), false));
                continue;
            }
            match &b.kind {
                Kind::Text(t) => {
                    let start = text.len();
                    self.collect_text(t, &b.style, &mut text, &mut after_space);
                    if text.len() > start {
                        events.push(Ev::Item(Item { owner: c, range: start..text.len(), wrap: ancestors[common] }));
                        common = ancestors.len() - 1;
                    }
                }
                Kind::Break => {
                    text.push('\n');
                    after_space = true;
                    events.push(Ev::Piece(Piece::Break, false));
                }
                Kind::Inline => {
                    events.push(Ev::Piece(Piece::Open(c), false));
                    ancestors.push(wraps(b.style.white_space));
                    stack.push((c, true));
                    stack.extend(b.children.iter().rev().map(|&k| (k, false)));
                }
                _ => {
                    text.push('\u{FFFC}');
                    after_space = false;
                    events.push(Ev::Piece(Piece::Atomic(c), ancestors[common]));
                    common = ancestors.len() - 1;
                }
            }
        }
        // Miejsca łamania liczymy dla całego tekstu, bo słowo może przechodzić przez `<b>`.
        let mut allowed = vec![false; text.len() + 1];
        for ((i, _), (_, boundary)) in text.char_indices().zip(analyze(text.chars())) {
            allowed[i] = matches!(boundary, Boundary::Line | Boundary::Mandatory);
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
        let mut last: Option<(usize, Id)> = None;
        for (i, ev) in events.iter().enumerate() {
            match ev {
                Ev::Item(item) => {
                    if let Some((j, owner)) = last {
                        joined[j] = owner != item.owner && spec(&self.tree.boxes[owner].style) == spec(&self.tree.boxes[item.owner].style);
                    }
                    last = Some((i, item.owner));
                }
                Ev::Piece(Piece::Open(b) | Piece::Close(b), _) => {
                    let (border, padding, margin) = self.edges(*b, 0.0);
                    let side = |e: Edges| if matches!(ev, Ev::Piece(Piece::Open(_), _)) { e.left } else { e.right };
                    last = last.filter(|_| side(border) == 0.0 && side(padding) == 0.0 && side(margin) == 0.0);
                }
                Ev::Piece(..) => last = None,
            }
        }
        let mut out = Pieces { list: Vec::new(), breaks: Vec::new() };
        let mut at = 0;
        for (ev, joined) in events.into_iter().zip(joined) {
            match ev {
                Ev::Item(item) => {
                    at = item.range.end;
                    self.split_text(item, &text, &allowed, joined, &mut out);
                }
                Ev::Piece(p, wrap) => {
                    let own_char = match p {
                        Piece::Atomic(_) => '\u{FFFC}'.len_utf8(),
                        Piece::Break => 1,
                        _ => 0,
                    };
                    out.breaks.push(wrap && allowed[at]);
                    out.list.push(p);
                    at += own_char;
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

    fn collect_text(&self, src: &str, style: &Style, out: &mut String, after_space: &mut bool) {
        let ws = style.white_space;
        let mut word_start = true;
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
                    word_start = true;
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
            match style.text_transform {
                TextTransform::Uppercase => out.extend(c.to_uppercase()),
                TextTransform::Lowercase => out.extend(c.to_lowercase()),
                TextTransform::Capitalize if word_start && c.is_alphabetic() => out.extend(c.to_uppercase()),
                _ => out.push(c),
            }
            word_start = !c.is_alphanumeric() && c != '\'' && c != '’';
        }
    }

    fn split_text(&self, Item { owner, range, wrap }: Item, text: &str, allowed: &[bool], joined: bool, out: &mut Pieces) {
        let style = &self.tree.boxes[owner].style;
        let can_wrap = wraps(style.white_space);
        let anywhere = style.word_break == WordBreak::BreakAll || style.rare.anywhere;
        let soft = style.rare.soft_hyphens;
        let src = &text[range.clone()];
        let mut start = 0;
        let mut cuts: Vec<(usize, bool)> = Vec::new(); // Koniec kawałka i czy kończy go nowa linia.
        for (i, c) in src.char_indices() {
            if i > start && can_wrap && ((allowed[range.start + i] && (soft || !src[..i].ends_with(SOFT_HYPHEN))) || anywhere && !c.is_whitespace()) {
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
        let mut from = 0;
        let mut first = true;
        for (end, newline) in cuts {
            if end > from {
                let (piece, w) = slice(&runs, from, end);
                let trailing = src[from..end].len() - src[from..end].trim_end_matches([' ', '\t']).len();
                let hangs = collapses(style.white_space) || style.white_space == WhiteSpace::PreWrap;
                let space = if trailing > 0 && hangs { slice(&runs, end - trailing, end).1 } else { 0.0 };
                out.breaks.push(if first { wrap && allowed[range.start] } else { true });
                let hyphen = if src[from..end].ends_with(SOFT_HYPHEN) { hyphen } else { 0.0 };
                out.list.push(Piece::Text { owner, runs: piece, w, space, hyphen });
                first = false;
            }
            from = end;
            if newline {
                out.breaks.push(false);
                out.list.push(Piece::Break);
                from += 1;
                first = false;
            }
        }
    }

    fn adjust_spacing(&self, style: &Style, src: &str, runs: &mut [Run]) {
        let tabs = src.contains('\t');
        if style.letter_spacing == 0.0 && style.word_spacing == 0.0 && !tabs && !src.contains('\n') {
            return;
        }
        let tab = match style.rare.tab_size {
            (px, true) => px,
            (n, _) => n * self.fonts.width(" ", &spec(style)),
        };
        let mut shift = 0.0;
        for g in runs.iter_mut().flat_map(|r| &mut r.glyphs) {
            g.x += shift;
            let c = src.as_bytes()[g.cluster as usize];
            let extra = match c {
                b'\t' if tab > 0.0 => (tab - g.x.rem_euclid(tab)) - g.advance,
                b'\n' => -g.advance,
                b' ' => style.letter_spacing + style.word_spacing,
                _ => style.letter_spacing,
            };
            if matches!(c, b'\t' | b'\n') {
                g.id = u16::MAX; // Znak sterujący nie ma rysunku.
            }
            g.advance += extra;
            shift += extra;
        }
    }

    fn cached_pieces(&mut self, id: Id) -> std::rc::Rc<Pieces> {
        if let Some(p) = self.pieces.get(&id) {
            return p.clone();
        }
        let p = std::rc::Rc::new(self.pieces(id));
        self.pieces.insert(id, p.clone());
        p
    }

    /// Najmniejsza i największa szerokość wierszy.
    pub(crate) fn lines_intrinsic(&mut self, id: Id) -> (f32, f32) {
        let pieces = self.cached_pieces(id);
        let (mut min, mut max): (f32, f32) = (0.0, 0.0);
        let (mut word, mut line, mut space, mut floats) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        // Spacja po słowie liczy się do minimum dopiero wtedy, gdy nie wolno za nią złamać wiersza.
        let mut hanging = 0.0f32;
        for (p, &can_break) in pieces.list.iter().zip(&pieces.breaks) {
            if can_break {
                min = min.max(word);
                (word, hanging) = (0.0, 0.0);
            }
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
                    let (a, b) = self.outer_intrinsic(*b);
                    min = min.max(a);
                    floats += b;
                    continue;
                }
                Piece::Absolute(_) => continue,
                Piece::Break => {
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
                (space, hanging) = (sp, sp);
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
        let style = self.tree.boxes[id].style.clone();
        let strut = self.fonts.metrics(&spec(&style));
        let min_line = style.line_height_px(strut.line_height());
        let mut lines: Vec<Line> = Vec::new();
        let mut open: Vec<Id> = Vec::new();
        let (mut i, mut y) = (0, 0.0f32);
        let mut pending: Vec<Piece> = pieces.list.clone();
        let mut breaks = pieces.breaks.clone();
        let clamp = if style.line_clamp > 0 { style.line_clamp as usize } else { usize::MAX };
        let mut first = true;
        let (narrow, limit) = self.even(id, &pieces, floats, origin, width, height);
        while i < pending.len() && lines.len() < clamp {
            let (mut left, mut right) = floats.band(origin.1 + y, min_line, origin.0, origin.0 + width);
            let indent = if first { style.text_indent.resolve(width) } else { 0.0 };
            let mut x = indent;
            let line_start = i;
            let mut last_break: Option<usize> = None;
            let mut content = false;
            let mut forced = false;
            // Do tego kawałka wiadomo już, że tekst się nie mieści.
            let mut stuck = 0;
            while i < pending.len() {
                let room = |hyphen: f32| hyphen == 0.0 || x + hyphen <= right - left + 0.01;
                if breaks[i] && content && !matches!(pending[i - 1], Piece::Text { hyphen, .. } if !room(hyphen)) {
                    last_break = Some(i);
                }
                let (w, space) = match &pending[i] {
                    Piece::Text { w, space, .. } => (*w, *space),
                    p @ (Piece::Open(_) | Piece::Close(_)) => (self.side(p, width), 0.0),
                    Piece::Atomic(b) => {
                        self.layout_atomic(*b, width, height);
                        let b = &self.tree.boxes[*b];
                        (b.w + b.margin.h(), 0.0)
                    }
                    Piece::Float(b) => {
                        // Element pływający trafia obok bieżącego wiersza, jeśli się zmieści, a inaczej pod niego.
                        // Liczy się też dalszy tekst, którego nie da się od wiersza oderwać.
                        let end = x + self.unbroken(&pending, &breaks, i + 1, width).0;
                        if end > right - left + 0.01
                            && let Some(b) = last_break.filter(|&b| b < i)
                        {
                            i = b;
                            break;
                        }
                        self.layout_atomic(*b, width, height);
                        let fw = self.tree.boxes[*b].w + self.tree.boxes[*b].margin.h();
                        let fits = !content || end.max(x) + fw <= right - left;
                        let top = origin.1 + if fits { y } else { y + min_line };
                        self.place_float(*b, floats, origin, width, top);
                        if fits {
                            (left, right) = floats.band(origin.1 + y, min_line, origin.0, origin.0 + width);
                        }
                        i += 1;
                        continue;
                    }
                    Piece::Absolute(b) => {
                        let b = &mut self.tree.boxes[*b];
                        (b.x, b.y) = (left - origin.0 + x, y);
                        i += 1;
                        continue;
                    }
                    Piece::Break => {
                        i += 1;
                        forced = true;
                        break;
                    }
                };
                let avail = if lines.len() >= narrow { limit.min(right - left) } else { right - left };
                // Margines na błąd zaokrągleń, żeby tekst nie łamał się we własnej szerokości.
                let over = x + w - space - avail - 0.01;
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
                    if !content && (left > origin.0 || right < origin.0 + width) {
                        // Obok elementów pływających jest za ciasno: schodzimy niżej.
                        if let Some(next) = floats.next_edge(origin.1 + y) {
                            y = next - origin.1;
                            (left, right) = floats.band(origin.1 + y, min_line, origin.0, origin.0 + width);
                            continue;
                        }
                    }
                    if let Piece::Text { owner, runs, .. } = &pending[i] {
                        let s = &self.tree.boxes[*owner].style;
                        let split = s.overflow_wrap != OverflowWrap::Normal || s.word_break == WordBreak::BreakWord;
                        if split && wraps(s.white_space)
                            && let Some((a, b)) = split_at_width(runs, avail - x, !content)
                        {
                            let owner = *owner;
                            let measure = |r: &[Run]| r.iter().flat_map(|r| &r.glyphs).map(|g| g.advance).sum::<f32>();
                            let (wa, wb) = (measure(&a), measure(&b));
                            pending[i] = Piece::Text { owner, runs: a, w: wa, space: 0.0, hyphen: 0.0 };
                            pending.insert(i + 1, Piece::Text { owner, runs: b, w: wb, space, hyphen: 0.0 });
                            breaks.insert(i + 1, true);
                            i += 1;
                            break;
                        }
                    }
                }
                x += w;
                content |= matches!(pending[i], Piece::Text { .. } | Piece::Atomic(_));
                i += 1;
            }
            let end = i;
            // Wyraz podzielony na miękkim łączniku dostaje widoczny łącznik.
            if !forced && end < pending.len()
                && let Some(Piece::Text { owner, runs, w, hyphen, .. }) = pending[line_start..end].last_mut().filter(|p| matches!(p, Piece::Text { hyphen, .. } if *hyphen > 0.0))
            {
                append(runs, &self.fonts.shape("-", &spec(&self.tree.boxes[*owner].style)), *w);
                *w += *hyphen;
            }
            let clamped = lines.len() + 1 == clamp && end < pending.len();
            let last = end >= pending.len() || forced;
            let line = self.finish_line(id, &pending[line_start..end], &mut open, LineBox { left: left - origin.0, avail: right - left, indent, y, last, clamped }, width);
            if line.h > 0.0 || !line.frags.is_empty() || forced {
                y += if line.h == 0.0 && forced { min_line } else { line.h };
                lines.push(line);
            }
            first = false;
        }
        let b = &mut self.tree.boxes[id];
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
                Piece::Float(_) | Piece::Break => return NONE,
            });
        }
        // Początki wierszy o szerokości `avail`, zwężonej od wiersza `from`. Nic, gdy jakieś słowo się nie mieści.
        let indent = style.text_indent.resolve(width);
        let lines = |from: usize, limit: f32| -> Option<Vec<(usize, f32)>> {
            let mut out = vec![(0, 0.0)];
            let (mut x, mut last, mut i) = (indent, None, 0);
            while i < units.len() {
                let (w, space, can) = units[i];
                if can && i > out.last()?.0 {
                    last = Some((i, x - units[i - 1].1));
                }
                if x + w - space > if out.len() > from { limit } else { width } + 0.01 {
                    let (at, end) = last.take()?;
                    out.last_mut()?.1 = end;
                    out.push((at, 0.0));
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
                if lines(0, mid).is_some_and(|l| l.len() <= n) { hi = mid } else { lo = mid }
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
                Piece::Atomic(_) | Piece::Break => break,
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

    fn finish_line(&mut self, id: Id, pieces: &[Piece], open: &mut Vec<Id>, lb: LineBox, width: f32) -> Line {
        let container = self.tree.boxes[id].style.clone();
        let root = self.fonts.metrics(&spec(&container));
        // Pionowy zasięg wiersza względem jego linii bazowej.
        let leading = |lh: f32, m: &Metrics| {
            // Jak w Chrome: górna połowa w dół do pełnego piksela, żeby linia bazowa nie wypadała między pikselami.
            let above = ((lh - m.ascent - m.descent) / 2.0).floor();
            (m.ascent + above, lh - m.ascent - above)
        };
        let mut extent = leading(container.line_height_px(root.line_height()), &root);
        let has_content = pieces.iter().any(|p| match p {
            // Znak zerowej szerokości też jest treścią. Pusty jest tylko wiersz z samych złączonych odstępów.
            Piece::Text { w, space, .. } => *w > 0.0 || *space == 0.0,
            Piece::Atomic(_) => true,
            Piece::Open(b) | Piece::Close(b) => {
                let e = self.edges(*b, width);
                e.0.h() + e.1.h() + e.2.h() > 0.0
            }
            _ => false,
        });
        struct Open {
            id: Id,
            x: f32,
            first: bool,
            shift: f32,
            slot: usize,
        }
        let mut x = lb.indent;
        let mut frags: Vec<Frag> = Vec::new();
        let mut shifts: Vec<f32> = Vec::new(); // Przesunięcie linii bazowej dla każdej części.
        let mut edge_aligned: Vec<(usize, bool, f32)> = Vec::new();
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

        let open_box = |this: &Self, extent: &mut (f32, f32), stack: &mut Vec<Open>, frags: &mut Vec<Frag>, shifts: &mut Vec<f32>, b: Id, x: f32, first: bool| {
            let s = &this.tree.boxes[b].style;
            let m = this.fonts.metrics(&spec(s));
            let parent_shift = stack.last().map_or(0.0, |o| o.shift);
            let parent_style = stack.last().map_or(&container, |o| &this.tree.boxes[o.id].style);
            let pm = this.fonts.metrics(&spec(parent_style));
            let lh = s.line_height_px(m.line_height());
            let shift = parent_shift + vertical_shift(&s.vertical_align, parent_style, &pm, (m.ascent, m.descent), lh);
            let (a, d) = leading(lh, &m);
            *extent = (extent.0.max(a - shift), extent.1.max(d + shift));
            frags.push(Frag::Box { owner: b, x, y: 0.0, w: 0.0, h: 0.0, first, last: false });
            shifts.push(shift);
            stack.push(Open { id: b, x, first, shift, slot: frags.len() - 1 });
        };
        // Elementy otwarte w poprzednim wierszu ciągną się dalej.
        for &b in open.iter() {
            open_box(self, &mut extent, &mut stack, &mut frags, &mut shifts, b, x, false);
        }
        let mut max_edge = 0.0f32;
        let close = |this: &Self, o: Open, frags: &mut Vec<Frag>, end: f32, last: bool| {
            let s = &this.tree.boxes[o.id].style;
            let m = this.fonts.metrics(&spec(s));
            let (border, padding, margin) = this.edges(o.id, width);
            let x0 = o.x + if o.first { margin.left } else { 0.0 };
            let x1 = end - if last { margin.right } else { 0.0 };
            let top = o.shift - m.ascent - padding.top - border.top;
            let h = m.ascent + m.descent + padding.v() + border.v();
            frags[o.slot] = Frag::Box { owner: o.id, x: x0, y: top, w: (x1 - x0).max(0.0), h, first: o.first, last };
        };
        for (i, p) in pieces.iter().enumerate() {
            let shift = stack.last().map_or(0.0, |o| o.shift);
            match p {
                Piece::Text { owner, runs, w, space, .. } => {
                    let shown = if Some(i) == last_text && trailing > 0.0 { w - space } else { *w };
                    // Sąsiednie kawałki tego samego tekstu łączymy, żeby malować je jednym poleceniem.
                    let joined = match frags.last_mut() {
                        Some(Frag::Text { owner: o, x: fx, w: fw, runs: r, .. }) if o == owner => {
                            append(r, runs, x - *fx);
                            *fw = x + shown - *fx;
                            true
                        }
                        _ => false,
                    };
                    let s = stack.last().map_or(&container, |o| &self.tree.boxes[o.id].style);
                    if s.line_height == LineHeight::Normal {
                        // Zwykła wysokość wiersza mieści każdy użyty krój, także zapasowy, na przykład emoji.
                        for m in runs.iter().filter_map(|r| r.face.metrics(s.font_size)) {
                            let (a, d) = leading(m.line_height(), &m);
                            extent = (extent.0.max(a - shift), extent.1.max(d + shift));
                        }
                    }
                    if !joined {
                        frags.push(Frag::Text { owner: *owner, x, y: 0.0, w: shown, runs: runs.clone() });
                        shifts.push(shift);
                    }
                    x += shown;
                }
                Piece::Open(b) => {
                    open_box(self, &mut extent, &mut stack, &mut frags, &mut shifts, *b, x, true);
                    open.push(*b);
                    let e = self.edges(*b, width);
                    x += e.0.left + e.1.left + e.2.left;
                }
                Piece::Close(b) => {
                    let e = self.edges(*b, width);
                    x += e.0.right + e.1.right + e.2.right;
                    if let Some(o) = stack.pop() {
                        close(self, o, &mut frags, x, true);
                    }
                    open.pop();
                }
                Piece::Atomic(b) => {
                    let bx = &self.tree.boxes[*b];
                    let outer = bx.h + bx.margin.v();
                    // Bez wierszy w środku linią bazową jest dolny margines.
                    let base = bx.baseline.filter(|_| bx.style.display != Display::InlineBlock || !bx.style.overflow_hidden()).map_or(outer, |v| v + bx.margin.top);
                    let parent_style = stack.last().map_or(&container, |o| &self.tree.boxes[o.id].style);
                    let pm = self.fonts.metrics(&spec(parent_style));
                    let va = bx.style.vertical_align.clone();
                    let margin_left = bx.margin.left;
                    let w = bx.w + bx.margin.h();
                    if matches!(va, VAlign::Top | VAlign::Bottom) {
                        edge_aligned.push((frags.len(), va == VAlign::Top, outer));
                        max_edge = max_edge.max(outer);
                    }
                    let s = shift + vertical_shift(&va, parent_style, &pm, (base, outer - base), outer);
                    if !matches!(va, VAlign::Top | VAlign::Bottom) {
                        extent = (extent.0.max(base - s), extent.1.max(outer - base + s));
                    }
                    let margin_top = self.tree.boxes[*b].margin.top;
                    let bx = &mut self.tree.boxes[*b];
                    (bx.x, bx.y) = (x + margin_left, -base + margin_top);
                    frags.push(Frag::Atomic(*b));
                    shifts.push(s);
                    x += w;
                }
                Piece::Float(_) | Piece::Absolute(_) | Piece::Break => {}
            }
        }
        let content_end = x;
        // Spacja kończąca wiersz znika razem z glifem, więc nie trafia pod podkreślenie, w tło odnośnika ani do justowania.
        if trailing > 0.0
            && let Some(Frag::Text { w, runs, .. }) = frags.iter_mut().rfind(|f| matches!(f, Frag::Text { .. }))
        {
            for r in runs.iter_mut() {
                r.glyphs.retain(|g| g.x < *w - 0.01);
            }
            runs.retain(|r| !r.glyphs.is_empty());
        }
        while let Some(o) = stack.pop() {
            close(self, o, &mut frags, content_end, false);
        }
        if !has_content {
            // Wiersz bez treści, np. same białe znaki, nie zajmuje miejsca.
            return Line { y: lb.y, h: 0.0, base: 0.0, frags: Vec::new() };
        }
        let (up, down) = (extent.0, extent.1.max(max_edge - extent.0));
        let mut cut = None;
        if container.overflow_hidden() && (container.ellipsis && content_end > lb.avail + 0.5 || lb.clamped) {
            cut = Some(lb.avail);
        }
        let free = (lb.avail - content_end).max(0.0);
        let align = match container.rare.align_last.filter(|_| lb.last).unwrap_or(container.text_align) {
            TextAlign::Start => if container.rtl { TextAlign::Right } else { TextAlign::Left },
            TextAlign::End => if container.rtl { TextAlign::Left } else { TextAlign::Right },
            a => a,
        };
        let dx = lb.left
            + match align {
                TextAlign::Center | TextAlign::WebkitCenter => free / 2.0,
                TextAlign::Right => free,
                _ => 0.0,
            };
        if align == TextAlign::Justify && (!lb.last || container.rare.align_last.is_some()) && free > 0.0 {
            self.justify(&mut frags, free);
        }
        let baseline = lb.y + up;
        for (i, f) in frags.iter_mut().enumerate() {
            let base = match edge_aligned.iter().find(|e| e.0 == i) {
                Some((_, true, _)) => lb.y,
                Some((_, false, outer)) => lb.y + up + down - outer,
                None => baseline + shifts[i],
            };
            match f {
                Frag::Text { x, y, .. } => (*x, *y) = (*x + dx, base),
                Frag::Box { x, y, .. } => (*x, *y) = (*x + dx, *y + baseline),
                Frag::Atomic(b) => {
                    let b = &mut self.tree.boxes[*b];
                    b.x += dx;
                    b.y = if edge_aligned.iter().any(|e| e.0 == i) { base + b.margin.top } else { b.y + base };
                }
            }
        }
        if let Some(limit) = cut {
            self.ellipsize(&mut frags, lb.left + limit, id, baseline);
        }
        Line { y: lb.y, h: up + down, base: up, frags }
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

    /// Ucina wiersz do `limit` i kończy go wielokropkiem.
    fn ellipsize(&mut self, frags: &mut Vec<Frag>, limit: f32, id: Id, baseline: f32) {
        let container = self.tree.boxes[id].style.clone();
        let owner = frags.iter().rev().find_map(|f| if let Frag::Text { owner, .. } = f { Some(*owner) } else { None });
        let Some(owner) = owner else { return };
        let runs = self.fonts.shape("…", &spec(&container));
        let w: f32 = runs.iter().flat_map(|r| &r.glyphs).map(|g| g.advance).sum();
        let max = limit - w;
        let mut end = 0.0f32;
        for f in frags.iter_mut() {
            match f {
                Frag::Text { x, w, runs, .. } => {
                    for r in runs.iter_mut() {
                        r.glyphs.retain(|g| *x + g.x + g.advance <= max + 0.05);
                    }
                    runs.retain(|r| !r.glyphs.is_empty());
                    *w = runs.iter().flat_map(|r| &r.glyphs).map(|g| g.x + g.advance).fold(0.0, f32::max);
                    if !runs.is_empty() {
                        end = end.max(*x + *w);
                    }
                }
                Frag::Box { x, w, .. } => *w = w.min((limit - *x).max(0.0)),
                Frag::Atomic(b) => {
                    let b = &self.tree.boxes[*b];
                    if b.x + b.w <= max {
                        end = end.max(b.x + b.w);
                    }
                }
            }
        }
        frags.retain(|f| !matches!(f, Frag::Text { runs, .. } if runs.is_empty()));
        frags.push(Frag::Text { owner, x: end, y: baseline, w, runs });
    }
}

/// Miejsce na wiersz w kontenerze.
struct LineBox {
    left: f32,
    avail: f32,
    indent: f32,
    y: f32,
    last: bool,
    clamped: bool,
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

/// Położenie w poziomie miejsca przed klastrem `at`, względem początku części.
pub fn x_at(runs: &[Run], at: usize) -> f32 {
    let mut end = 0.0;
    for g in runs.iter().flat_map(|r| &r.glyphs) {
        if g.cluster as usize >= at {
            return g.x;
        }
        end = g.x + g.advance;
    }
    end
}

/// Glify z klastrów `from..to`, przesunięte tak, by zaczynały się w zerze.
fn slice(runs: &[Run], from: usize, to: usize) -> (Vec<Run>, f32) {
    let inside = |c: u32| (from..to).contains(&(c as usize));
    let origin = runs.iter().flat_map(|r| &r.glyphs).find(|g| inside(g.cluster)).map_or(0.0, |g| g.x);
    let mut w = 0.0;
    let out = runs
        .iter()
        .filter_map(|r| {
            let glyphs: Vec<_> = r
                .glyphs
                .iter()
                .filter(|g| inside(g.cluster))
                .map(|g| {
                    w += g.advance;
                    rf_text::Glyph { x: g.x - origin, ..*g }
                })
                .collect();
            (!glyphs.is_empty()).then(|| Run { face: r.face.clone(), glyphs })
        })
        .collect();
    (out, w)
}

fn append(to: &mut Vec<Run>, from: &[Run], dx: f32) {
    for r in from {
        let moved = r.glyphs.iter().map(|g| rf_text::Glyph { x: g.x + dx, ..*g });
        match to.last_mut() {
            Some(l) if std::rc::Rc::ptr_eq(&l.face, &r.face) => l.glyphs.extend(moved),
            _ => to.push(Run { face: r.face.clone(), glyphs: moved.collect() }),
        }
    }
}

/// Dzieli za długie słowo. `force` gwarantuje co najmniej jeden znak, żeby układ zawsze szedł naprzód.
fn split_at_width(runs: &[Run], width: f32, force: bool) -> Option<(Vec<Run>, Vec<Run>)> {
    let glyphs: Vec<_> = runs.iter().flat_map(|r| &r.glyphs).collect();
    let mut cut = glyphs.iter().position(|g| g.x + g.advance > width)?;
    if cut == 0 && force {
        cut = 1;
    }
    while cut < glyphs.len() && cut > 0 && glyphs[cut].cluster == glyphs[cut - 1].cluster {
        cut += 1;
    }
    if cut == 0 || cut >= glyphs.len() {
        return None;
    }
    let at = glyphs[cut].cluster as usize;
    Some((slice(runs, 0, at).0, slice(runs, at, usize::MAX).0))
}
