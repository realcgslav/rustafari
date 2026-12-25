//! Rozmiary pudełek: z CSS, z treści i z proporcji.
//!
//! Podstawa procentów wysokości nie krąży w parametrach, tylko w `Heights::base`: to wysokość kontenera pudełka,
//! które jest właśnie mierzone. Dzięki temu szerokość wynikająca z treści widzi obrazy z `height: 100%`.

use crate::{
    block::{FloatRow, Layout, symbol_size},
    inline::spec,
    tree::{Edges, Id, Kind, Natural, Widget},
    turn::Turn,
};
use rf_dom::Quirks;
use rf_css::{
    Len,
    style::{ContainerType, Display, Float, Size},
};
use std::cell::Cell;

/// Czy rozmiar zależy od kontenera.
pub(crate) fn percent(z: &Size) -> bool {
    *z == Size::Stretch || matches!(z, Size::Len(l) if l.has_percent())
}

#[derive(Default)]
pub(crate) struct Heights {
    /// Wysokość treści kontenera, jeśli jest ustalona.
    pub base: Option<f32>,
    /// To samo dla kontenera, w którym leży właśnie układane pudełko.
    pub outer: Option<f32>,
    /// Pudełko, którego wysokość narzuca z góry kontener: flex, siatka albo krawędzie z `position: absolute`.
    pub known: Option<(Id, f32)>,
    /// Pudełko o wysokości, która nie jest podstawą procentów, bo kontener wziął ją z treści.
    pub vague: Option<Id>,
    /// Procenty wysokości nie wychodzą poza komórkę, w której leżymy.
    pub cell: bool,
    /// Wysokość takiego elementu, który sam jest elastycznym kontenerem i ma ją rozdzielić.
    pub shared: Option<f32>,
    /// Miejsce na wiersze pudełka z `line-clamp`, które pisze w poprzek otoczenia.
    pub roof: Option<f32>,
    /// Czy coś zapytało o procent wysokości i czy zostało bez odpowiedzi.
    pub asked: Cell<bool>,
    pub missed: Cell<bool>,
}

impl Layout<'_> {
    /// Obramowanie, dopełnienie i margines. Procenty odnoszą się do szerokości kontenera.
    pub fn edges(&self, id: Id, base: f32) -> (Edges, Edges, Edges) {
        let b = &self.tree.boxes[id];
        if matches!(b.kind, Kind::Text(_) | Kind::Break) {
            return Default::default();
        }
        let s = &b.style;
        // Wiersze i kolumny tabeli nie mają własnych krawędzi, a komórka marginesu. Wyjątkiem są krawędzie scalone.
        let part = matches!(b.kind, Kind::Row | Kind::RowGroup | Kind::Column { .. });
        let border = if b.merged {
            // Pudełko ułożone wcześniej ma już rozstrzygniętą krawędź u siebie.
            self.merged.get(&id).copied().unwrap_or(b.border)
        } else if part {
            Edges::default()
        } else {
            Edges { top: s.border_top_width, right: s.border_right_width, bottom: s.border_bottom_width, left: s.border_left_width }
        };
        // Tabela ze scalonymi krawędziami nie ma dopełnienia.
        let merged = b.kind == Kind::Table && s.border_collapse || part;
        let p = |l: &Len| if merged { 0.0 } else { l.resolve(base).max(0.0) };
        let mut padding = Edges { top: p(&s.padding_top), right: p(&s.padding_right), bottom: p(&s.padding_bottom), left: p(&s.padding_left) };
        if b.widget == Widget::Select && s.native {
            // A native list keeps its text away from the edges and the arrow, whatever the padding. Measured in Chrome.
            let ([line, start, end], back) = ([1.0, 4.0, 16.0].map(|v| v * s.rare.zoomed), s.rtl);
            let (first, last) = if back { (end, start) } else { (start, end) };
            let add = if s.writing_mode.vertical() { [first, line, last, line] } else { [line, last, line, first] };
            (padding.top, padding.right, padding.bottom, padding.left) = (padding.top + add[0], padding.right + add[1], padding.bottom + add[2], padding.left + add[3]);
        }
        let m = |l: &Size| if let Size::Len(l) = l { l.resolve(base) } else { 0.0 };
        let margin = Edges { top: m(&s.margin_top), right: m(&s.margin_right), bottom: m(&s.margin_bottom), left: m(&s.margin_left) };
        (border, padding, if part || matches!(b.kind, Kind::Cell { .. }) { Edges::default() } else { margin })
    }

    pub(crate) fn set_edges(&mut self, id: Id, base: f32) {
        let (border, padding, mut margin) = self.edges(id, base);
        if let Some([_, top, _, bottom]) = self.initial_ink(id) {
            let [baseline, least, lowered] = self.tree.boxes[id].style.rare.letter;
            // The box stands at the first line, which the letter pushed down.
            margin.top += baseline - top - lowered;
            let tall = margin.top + border.v() + padding.v() + top + bottom;
            margin.bottom += (least - lowered - tall).max(0.0);
        }
        let b = &mut self.tree.boxes[id];
        (b.border, b.padding, b.margin) = (border, padding, margin);
    }

    /// Obramowanie z dopełnieniem w poziomie i w pionie.
    pub(crate) fn extra(&self, id: Id) -> (f32, f32) {
        let b = &self.tree.boxes[id];
        (b.border.h() + b.padding.h(), b.border.v() + b.padding.v())
    }

    /// Mierzy z podaną wysokością kontenera.
    pub(crate) fn within_height<R>(&mut self, base: Option<f32>, f: impl FnOnce(&mut Self) -> R) -> R {
        let above = std::mem::replace(&mut self.heights.base, base);
        let r = f(self);
        self.heights.base = above;
        r
    }

    /// Mierzy pudełko `id`, którego wysokość jest z góry znana.
    pub(crate) fn with_height<R>(&mut self, id: Id, h: Option<f32>, f: impl FnOnce(&mut Self) -> R) -> R {
        let above = self.heights.known;
        if let Some(h) = h {
            self.heights.known = Some((id, h));
        }
        let r = f(self);
        self.heights.known = above;
        r
    }

    // --- Rozmiary z CSS ---

    /// Zamienia wartość `width` albo `height` (`tall`) na wymiar całego obramowania.
    pub(crate) fn border_size(&self, id: Id, size: &Size, base: Option<f32>, tall: bool) -> Option<f32> {
        // Rozmiar podany tabeli z podpisem dotyczy jej samej, a nie pudełka, które obejmuje też podpis.
        let table = self.captioned(id).filter(|_| self.tree.boxes[id].item);
        let id = table.unwrap_or(id);
        // The table may not have been laid out yet.
        let edges = |t: Id| self.edges(t, base.filter(|_| !tall).unwrap_or(0.0));
        let extra = table.map_or(self.extra(id), |t| (edges(t).0.h() + edges(t).1.h(), edges(t).0.v() + edges(t).1.v()));
        let extra = if tall { extra.1 } else { extra.0 };
        let b = &self.tree.boxes[id];
        if tall && percent(size) {
            self.heights.asked.set(true);
            self.heights.missed.set(self.heights.missed.get() || base.is_none());
        }
        let v = match size {
            Size::Len(l) => l.resolve_opt(base)?,
            // Pionowe marginesy bloku w zwykłym przepływie łączą się z sąsiednimi, więc nie zabierają miejsca.
            Size::Stretch => {
                let margin = if !tall { b.margin.h() } else if self.isolated_margins(id) { b.margin.v() } else { 0.0 };
                return Some((base? - margin).max(extra));
            }
            _ => return None,
        };
        Some(if b.style.border_box { v.max(extra) } else { v.max(0.0) + extra })
    }

    /// Tabela w pudełku, które obejmuje też jej podpisy.
    pub(crate) fn captioned(&self, id: Id) -> Option<Id> {
        let b = &self.tree.boxes[id];
        if b.captioned { b.children.iter().copied().find(|&t| self.tree.boxes[t].kind == Kind::Table) } else { None }
    }

    fn isolated_margins(&self, id: Id) -> bool {
        let b = &self.tree.boxes[id];
        b.item || b.style.float != Float::None || b.style.display == Display::InlineBlock || self.tree.is_out_of_flow(id)
    }

    fn width_keyword(&mut self, id: Id, size: &Size, avail: f32) -> Option<f32> {
        let (min, max) = match size {
            Size::MinContent | Size::MaxContent | Size::FitContent => self.own_intrinsic(id),
            _ => return None,
        };
        Some(match size {
            Size::MinContent => min,
            Size::MaxContent => max,
            _ => max.min(avail.max(min)),
        })
    }

    /// Stosuje `min-width` i `max-width`, a przy szerokości `auto` też granice wysokości przeniesione przez proporcje.
    pub(crate) fn clamp_width(&mut self, id: Id, w: f32, base: f32) -> f32 {
        let auto = !matches!(self.tree.boxes[id].style.width, Size::Len(_) | Size::Stretch) && self.tree.boxes[id].kind != Kind::Replaced;
        let (least, most) = if auto { self.transferred(id, false) } else { (0.0, f32::MAX) };
        self.limit_width(id, w.min(most).max(least), base)
    }

    /// Stosuje tylko `min-width` i `max-width`.
    pub(crate) fn limit_width(&mut self, id: Id, w: f32, base: f32) -> f32 {
        let s = self.tree.boxes[id].style.clone();
        let extra = self.extra(id).0;
        let room = base - self.tree.boxes[id].margin.h();
        let mut w = w;
        if let Some(max) = self.border_size(id, &s.max_width, Some(base), false).or_else(|| self.width_keyword(id, &s.max_width, room)) {
            w = w.min(max);
        }
        if let Some(min) = self.border_size(id, &s.min_width, Some(base), false).or_else(|| self.width_keyword(id, &s.min_width, room)) {
            w = w.max(min);
        }
        // Tabela nigdy nie jest węższa niż jej treść.
        let table = self.tree.boxes[id].kind == Kind::Table || self.turned_table(id);
        if table && !(s.table_fixed && s.width != Size::Auto) {
            w = w.max(self.min_content(id));
        }
        w.max(extra)
    }

    pub(crate) fn clamp_height(&self, id: Id, h: f32, base: Option<f32>) -> f32 {
        self.limit_height(id, h, base, None)
    }

    /// Stosuje `min-height` i `max-height`. `content` to wysokość wynikająca z treści, jeśli jest już znana.
    pub(crate) fn limit_height(&self, id: Id, h: f32, base: Option<f32>, content: Option<f32>) -> f32 {
        let s = &self.tree.boxes[id].style;
        // A field with a height in percent can be squeezed, so its content sets no minimum.
        let content = content.filter(|_| !(self.squeezes(id) && (percent(&s.max_height) || percent(&s.height))));
        let get = |z: &Size| self.border_size(id, z, base, true).or(content.filter(|_| matches!(z, Size::MinContent | Size::MaxContent | Size::FitContent)));
        let h = get(&s.max_height).map_or(h, |max| h.min(max));
        get(&s.min_height).map_or(h, |min| h.max(min)).max(self.extra(id).1)
    }

    /// Szerokość z CSS albo `None` dla `auto`.
    pub(crate) fn specified_width(&mut self, id: Id, base: f32) -> Option<f32> {
        let s = self.tree.boxes[id].style.clone();
        let margin = self.tree.boxes[id].margin.h();
        self.border_size(id, &s.width, Some(base), false).or_else(|| self.width_keyword(id, &s.width, base - margin))
    }

    pub(crate) fn specified_height(&self, id: Id, base: Option<f32>) -> Option<f32> {
        self.border_size(id, &self.tree.boxes[id].style.height, base, true)
    }

    /// `flex-basis` jako długość całego obramowania.
    pub(crate) fn basis(&self, id: Id, base: Option<f32>, tall: bool) -> Option<f32> {
        self.border_size(id, &self.tree.boxes[id].style.flex_basis, base, tall)
    }

    /// Wysokość pudełka, zanim powstanie jego układ: narzucona albo z CSS, już z ograniczeniami.
    pub(crate) fn definite_height(&self, id: Id, base: Option<f32>) -> Option<f32> {
        let known = self.heights.known.filter(|k| k.0 == id).map(|k| k.1);
        known.or_else(|| self.specified_height(id, base).map(|h| self.clamp_height(id, h, base)))
    }

    /// Czy pudełko tylko grupuje treść, więc procenty jego dzieci liczą się od dalszego przodka.
    pub(crate) fn see_through(&self, id: Id) -> bool {
        let b = &self.tree.boxes[id];
        matches!(b.kind, Kind::Block | Kind::Lines) && !b.item && (b.opened || b.node.is_none() && b.style.content.is_none())
    }

    /// `<html>` i `<body>` strony bez doctype wypełniają okno, choć ich wysokość wynika z treści.
    pub(crate) fn old_page(&self, id: Id) -> bool {
        let b = &self.tree.boxes[id];
        self.doc.quirks == Quirks::Full && b.kind == Kind::Block && !self.tree.is_out_of_flow(id) && !self.tree.is_float(id) && (id == self.tree.root || b.node.is_some_and(|n| self.doc.is_html(n, "body")))
    }

    /// Na stronie bez doctype procenty wysokości omijają bloki, których wysokość wynika z treści.
    pub(crate) fn old_through(&self, id: Id) -> bool {
        let b = &self.tree.boxes[id];
        self.doc.quirks == Quirks::Full && matches!(b.kind, Kind::Block | Kind::Lines) && !b.item && !self.tree.is_out_of_flow(id) && !self.heights.cell
    }

    /// Podstawa procentów wysokości dla dzieci mierzonego pudełka.
    fn inner_base(&self, id: Id) -> Option<f32> {
        if self.see_through(id) || self.tree.boxes[id].kind == Kind::Inline || self.old_through(id) && self.definite_height(id, self.heights.base).is_none() {
            return self.heights.base;
        }
        if matches!(self.tree.boxes[id].kind, Kind::Cell { .. } | Kind::Row | Kind::RowGroup | Kind::Table | Kind::Turn(_)) {
            return None;
        }
        let s = &self.tree.boxes[id].style;
        let h = self.definite_height(id, self.heights.base).or_else(|| {
            // Sama szerokość też wyznacza wysokość, jeśli są proporcje.
            let Size::Len(l) = &s.width else { return None };
            s.aspect_ratio.filter(|_| !l.has_percent())?;
            let h = self.ratio_height(id, self.border_size(id, &s.width, None, false)?)?;
            Some(self.clamp_height(id, h, self.heights.base))
        });
        h.map(|h| (h - self.extra(id).1).max(0.0))
    }

    // --- Proporcje ---

    /// Naturalny rozmiar treści obrazu albo punktora.
    fn natural(&self, id: Id) -> Natural {
        let b = &self.tree.boxes[id];
        if b.style.rare.contain.size {
            return Natural { w: b.style.rare.contain_width.size.or(Some(0.0)), h: b.style.rare.contain_height.size.or(Some(0.0)), ratio: None };
        }
        match b.widget {
            Widget::Symbol(k) => {
                let m = self.fonts.metrics(&spec(&b.style));
                Natural::fixed(symbol_size(k, b.style.font_size, m.ascent), m.ascent)
            }
            _ => b.natural.unwrap_or(Natural::fixed(0.0, 0.0)),
        }
    }

    /// Szerokość podzielona przez wysokość i to, czy dotyczy całego obramowania, a nie samej treści.
    fn ratio(&self, id: Id) -> Option<(f32, bool)> {
        let b = &self.tree.boxes[id];
        let own = b.style.aspect_ratio.and_then(|r| Some((r.value()?, r.auto)));
        let natural = || if b.kind == Kind::Replaced { self.natural(id).ratio.map(|r| (r, false)) } else { None };
        match own {
            Some((r, false)) => Some((r, b.style.border_box)),
            own => natural().or(own.map(|o| (o.0, false))),
        }
    }

    /// Szerokość, którą proporcje dają pudełku o wysokości `h`.
    pub(crate) fn ratio_width(&self, id: Id, h: f32) -> Option<f32> {
        let ((r, whole), extra) = (self.ratio(id)?, self.extra(id));
        Some(if whole { (h * r).max(extra.0) } else { (h - extra.1).max(0.0) * r + extra.0 })
    }

    pub(crate) fn ratio_height(&self, id: Id, w: f32) -> Option<f32> {
        let ((r, whole), extra) = (self.ratio(id)?, self.extra(id));
        Some(if whole { (w / r).max(extra.1) } else { (w - extra.0).max(0.0) / r + extra.1 })
    }

    /// Szerokość ze znanej wysokości i `aspect-ratio`. Obrazy liczy osobno `replaced_size`.
    pub(crate) fn width_from_ratio(&mut self, id: Id, base_h: Option<f32>) -> Option<f32> {
        let b = &self.tree.boxes[id];
        b.style.aspect_ratio.filter(|_| !matches!(b.kind, Kind::Replaced | Kind::Table | Kind::Cell { .. }))?;
        let h = self.definite_height(id, base_h)?;
        self.ratio_width_with_content(id, h)
    }

    /// Szerokość z proporcji nie może być mniejsza niż treść, chyba że autor na to pozwoli.
    pub(crate) fn ratio_width_with_content(&mut self, id: Id, h: f32) -> Option<f32> {
        let w = self.ratio_width(id, h)?;
        let s = &self.tree.boxes[id].style;
        let grows = s.min_width == Size::Auto && !s.scrolls();
        Some(if grows { w.max(self.content_widths(id).0) } else { w })
    }

    /// Granice drugiego wymiaru (`tall`: wysokości) przeniesione przez proporcje.
    pub(crate) fn transferred(&mut self, id: Id, tall: bool) -> (f32, f32) {
        const NONE: (f32, f32) = (0.0, f32::MAX);
        if self.ratio(id).is_none() || !tall && self.definite_height(id, self.heights.base).is_some() {
            return NONE;
        }
        let s = &self.tree.boxes[id].style;
        let (min, max) = if tall { (&s.min_width, &s.max_width) } else { (&s.min_height, &s.max_height) };
        let base = if tall { None } else { self.heights.base };
        let get = |z: &Size| {
            let v = self.border_size(id, z, base, !tall)?;
            if tall { self.ratio_height(id, v) } else { self.ratio_width(id, v) }
        };
        let least = get(min).unwrap_or(0.0);
        (least, get(max).unwrap_or(f32::MAX).max(least))
    }

    // --- Szerokości wynikające z treści ---

    /// Najmniejsza i największa szerokość obramowania z pominięciem `width`, ale z uwzględnieniem proporcji.
    pub(crate) fn intrinsic(&mut self, id: Id) -> (f32, f32) {
        let b = &self.tree.boxes[id];
        if b.style.aspect_ratio.is_none() || matches!(b.kind, Kind::Replaced | Kind::Table | Kind::Cell { .. }) {
            return self.content_widths(id);
        }
        if let Some(w) = self.width_from_ratio(id, self.heights.base) {
            return (w, w);
        }
        let ((min, max), (least, most)) = (self.content_widths(id), self.transferred(id, false));
        (min.min(most).max(least), max.min(most).max(least))
    }

    /// To samo dla pudełka, które ma już właściwe dopełnienie. Wkłady w szerokość rodzica pomijają w nim procenty.
    fn own_intrinsic(&mut self, id: Id) -> (f32, f32) {
        if self.tree.boxes[id].kind == Kind::Replaced {
            return self.content_widths(id);
        }
        let (border, padding, _) = self.edges(id, 0.0);
        // Element, który pisze w poprzek otoczenia, zmierzył się już razem z prawdziwym dopełnieniem.
        let more = if self.across(id) { 0.0 } else { (self.extra(id).0 - border.h() - padding.h()).max(0.0) };
        let (min, max) = self.intrinsic(id);
        (min + more, max + more)
    }

    /// Najmniejsza i największa szerokość obramowania, która wynika z samej treści.
    pub(crate) fn content_widths(&mut self, id: Id) -> (f32, f32) {
        if self.tree.boxes[id].kind == Kind::Replaced {
            // Obraz, który ma tylko proporcje, bierze miejsce, a sam go nie wymaga.
            let w = if self.tree.boxes[id].style.width == Size::Auto && self.unsized_image(id) { self.extra(id).0 } else { self.scaled(id, None, None, self.heights.base).0 };
            return (w, w);
        }
        // The height that the box itself takes a percentage of decides too, through proportions of what is inside.
        let asked = self.heights.asked.replace(false);
        let base = self.inner_base(id);
        let own = self.heights.asked.replace(asked || self.heights.asked.get());
        if let Some(i) = self.tree.boxes[id].intrinsic
            && self.tree.boxes[id].packed == (self.packed, self.flows.spanning.is_some())
            && self.tree.notes.measured.get(&id).is_none_or(|b| *b == base)
        {
            return i;
        }
        // Measuring a grid lays its items out on trial.
        self.tree.boxes[id].key = 0;
        let asked = self.heights.asked.replace(false);
        let packed = self.packed;
        self.packed |= crate::block::packs(&self.tree.boxes[id].kind);
        let above = self.flows.spanning;
        self.flows.spanning = above.map(|_| (0.0, 0.0));
        let r = self.within_height(base, |l| l.measure_contents(id));
        // The width of a box that spans columns goes past this one, to the container of the columns.
        let passed = self.flows.spanning.unwrap_or_default();
        self.flows.spanning = above.map(|a| (a.0.max(passed.0), a.1.max(passed.1)));
        self.packed = packed;
        if own || self.heights.asked.get() {
            // Obraz odnosi się do kontenera, a nie do siebie.
            self.tree.notes.measured.insert(id, base);
        }
        self.heights.asked.set(asked || self.heights.asked.get());
        // Whoever asks again has to get that width too, and it isn't in the result.
        (self.tree.boxes[id].intrinsic, self.tree.boxes[id].packed) = (Some(r).filter(|_| passed == (0.0, 0.0)), (packed, above.is_some()));
        r
    }

    fn measure_contents(&mut self, id: Id) -> (f32, f32) {
        if let Kind::Turn(t) = self.tree.boxes[id].kind
            && t.swap
        {
            self.set_edges(id, 0.0);
            return self.measure_turned(id, None);
        }
        let (border, padding, _) = self.edges(id, 0.0);
        let extra = border.h() + padding.h();
        let control = self.control_size(id).map(|c| c.0).filter(|w| *w > 0.0);
        // Elementy na wszystkie kolumny nie mnożą się przez ich liczbę.
        let columns = self.is_columns(id);
        let above = self.flows.spanning;
        if columns || self.isolates(id) || self.tree.boxes[id].style.anchors_fixed() {
            self.flows.spanning = columns.then_some((0.0, 0.0));
        }
        let contain = self.tree.boxes[id].style.rare.contain;
        let hidden = contain.size || contain.inline;
        let (min, max) = match self.tree.boxes[id].kind.clone() {
            // Rozmiar kontenera nie może zależeć od treści, bo treść zależy od niego.
            _ if self.tree.boxes[id].style.rare.container_type != ContainerType::Normal => (0.0, 0.0),
            _ if hidden => {
                let w = self.tree.boxes[id].style.rare.contain_width.size.unwrap_or(0.0);
                (w, w)
            }
            _ if control.is_some() => (control.unwrap(), control.unwrap()),
            Kind::Lines if self.tree.boxes[id].widget == Widget::Select => {
                let w = self.select_width(id);
                (w, w)
            }
            Kind::Lines => self.lines_intrinsic(id),
            Kind::Flex => self.flex_intrinsic(id),
            Kind::Grid => self.grid_intrinsic(id),
            Kind::Table => self.table_intrinsic(id),
            _ => {
                let (mut min, mut max, mut floats) = (0.0f32, 0.0f32, FloatRow::default());
                for c in self.tree.boxes[id].children.clone() {
                    if self.tree.is_out_of_flow(c) {
                        continue;
                    }
                    let (a, b) = self.outer_intrinsic(c);
                    // Podpis zawija się do szerokości tabeli, a rozpycha ją dopiero najdłuższym słowem.
                    let b = if self.tree.boxes[id].captioned && self.tree.boxes[c].kind != Kind::Table { a } else { b };
                    if self.tree.boxes[c].style.rare.column_span_all
                        && let Some(s) = &mut self.flows.spanning
                    {
                        *s = (s.0.max(a), s.1.max(b));
                        continue;
                    }
                    min = min.max(a);
                    if self.tree.is_float(c) {
                        max = max.max(floats.add(&self.tree.boxes[c].style, b));
                    } else {
                        floats = FloatRow::default();
                        max = max.max(b);
                    }
                }
                // Pary z ruby nie łamiemy.
                (if self.tree.boxes[id].kind == Kind::Ruby { max } else { min }, max)
            }
        };
        let spanning = self.flows.spanning.unwrap_or_default();
        if columns || self.flows.spanning.is_none() {
            self.flows.spanning = above;
        }
        let (min, max) = if columns && !(hidden && self.tree.boxes[id].style.rare.contain_width.size.is_some()) {
            let (min, max) = self.columns_intrinsic(id, (min, max));
            (min.max(spanning.0), max.max(spanning.1))
        } else {
            (min, max)
        };
        (min + extra, max.max(min) + extra)
    }

    /// Wkład pudełka w szerokość rodzica, z jego `width`, ograniczeniami i marginesem.
    pub(crate) fn outer_intrinsic(&mut self, id: Id) -> (f32, f32) {
        let b = &self.tree.boxes[id];
        let real = (b.border, b.padding, b.margin);
        self.set_edges(id, 0.0);
        let r = self.contribution(id);
        let b = &mut self.tree.boxes[id];
        (b.border, b.padding, b.margin) = real;
        r
    }

    fn contribution(&mut self, id: Id) -> (f32, f32) {
        let s = self.tree.boxes[id].style.clone();
        let fixed = |this: &Self, z: &Size| if percent(z) { None } else { this.border_size(id, z, None, false) };
        let (mut min, mut max) = match fixed(self, &s.width) {
            Some(w) => (w, w),
            None => match (&s.width, self.intrinsic(id)) {
                (Size::MinContent, (a, _)) => (a, a),
                (Size::MaxContent, (_, b)) => (b, b),
                (_, both) => both,
            },
        };
        // Procent szerokości nie może wymusić minimum dla obrazów i pól, które da się ścisnąć.
        if self.squeezes(id) && (percent(&s.width) || percent(&s.max_width)) {
            min = 0.0;
        }
        // `fit-content` takes the room there is, so as a limit it changes neither the smallest nor the largest size.
        let limit = |this: &mut Self, z: &Size| match z {
            Size::MinContent => Some((this.intrinsic(id).0, this.intrinsic(id).0)),
            Size::MaxContent => Some((this.intrinsic(id).1, this.intrinsic(id).1)),
            Size::FitContent => Some(this.intrinsic(id)),
            z => fixed(this, z).map(|v| (v, v)),
        };
        if let Some(m) = limit(self, &s.max_width) {
            (min, max) = (min.min(m.0), max.min(m.1));
        }
        // Procent w najmniejszej szerokości liczy się tu od zera, a nie znosi jej całej.
        let floor = match &s.min_width {
            Size::Len(l) if l.has_percent() => Size::Len(Len::px(l.resolve(0.0))),
            z => z.clone(),
        };
        if let Some(m) = limit(self, &floor) {
            (min, max) = (min.max(m.0), max.max(m.1));
        }
        if self.tree.boxes[id].kind == Kind::Table && s.table_fixed && percent(&s.width) {
            // Stałe kolumny zajmą tyle miejsca, ile dostaną.
            max = 1e6;
        }
        if self.tree.boxes[id].kind == Kind::Table && !(s.table_fixed && s.width != Size::Auto) {
            // Tabela nie da się ścisnąć poniżej treści, choćby miała podaną szerokość.
            let least = self.intrinsic(id).0;
            (min, max) = (min.max(least), max.max(least));
        }
        let margin = self.tree.boxes[id].margin.h();
        (min + margin, max + margin)
    }

    /// Obraz albo pole formularza, które może być mniejsze niż jego treść.
    pub(crate) fn squeezes(&self, id: Id) -> bool {
        let b = &self.tree.boxes[id];
        b.kind == Kind::Replaced || !matches!(b.widget, Widget::None | Widget::Fieldset | Widget::Legend)
    }

    /// A field whose width is a percentage shrinks in a flex row below its usual size.
    /// Chrome does this for neither buttons nor images.
    pub(crate) fn gives_way(&self, id: Id) -> bool {
        let b = &self.tree.boxes[id];
        percent(&b.style.width) && matches!(b.widget, Widget::Field { .. } | Widget::Area { .. } | Widget::File | Widget::Select | Widget::List { .. } | Widget::Range { .. })
    }

    /// Szerokość dopasowana do treści, ale nie większa niż dostępne miejsce.
    pub(crate) fn fit_content(&mut self, id: Id, avail: f32) -> f32 {
        if self.unsized_image(id) {
            return avail.max(self.extra(id).0);
        }
        let (min, max) = self.own_intrinsic(id);
        max.min(avail.max(min))
    }

    /// Obraz, o którym wiadomo tylko, jakie ma proporcje, wypełnia miejsce.
    pub(crate) fn unsized_image(&self, id: Id) -> bool {
        let b = &self.tree.boxes[id];
        let unsized_ = || matches!(self.natural(id), Natural { w: None, h: None, .. }) && self.ratio(id).is_some();
        b.kind == Kind::Replaced && unsized_() && self.definite_height(id, self.heights.base).is_none()
    }

    pub(crate) fn min_content(&mut self, id: Id) -> f32 {
        self.own_intrinsic(id).0
    }

    pub(crate) fn max_content(&mut self, id: Id) -> f32 {
        self.own_intrinsic(id).1
    }

    // --- Obrazy ---

    /// Rozmiar obrazu z zachowaniem proporcji. Podstawy procentów mogą być nieznane.
    pub(crate) fn replaced_size(&mut self, id: Id, base_w: Option<f32>, base_h: Option<f32>) -> (f32, f32) {
        self.set_edges(id, base_w.unwrap_or(0.0));
        let s = self.tree.boxes[id].style.clone();
        let w = self.border_size(id, &s.width, base_w, false);
        let (w, h) = self.scaled(id, w, base_w, base_h);
        let limited = match base_w {
            Some(b) => self.limit_width(id, w, b),
            None => w,
        };
        if limited == w { (w, h) } else { self.scaled(id, Some(limited), base_w, base_h) }
    }

    /// Rozmiar obrazu o szerokości `w` albo, bez niej, takiej, jaka wynika z wysokości i naturalnego rozmiaru.
    /// Wysokość ma już swoje ograniczenia, a szerokość wynikająca z nich jest z nimi zgodna.
    pub(crate) fn scaled(&mut self, id: Id, w: Option<f32>, base_w: Option<f32>, base_h: Option<f32>) -> (f32, f32) {
        let (natural, extra) = (self.natural(id), self.extra(id));
        let (nw, nh) = (natural.w.unwrap_or(300.0) + extra.0, natural.h.unwrap_or(150.0) + extra.1);
        let h = self.definite_height(id, base_h);
        let clamp = |this: &Self, h: f32| this.clamp_height(id, h, base_h);
        match (w, h) {
            (Some(w), Some(h)) => (w, self.limit_height(id, h, base_h, self.ratio_height(id, w))),
            (Some(w), None) => {
                let tall = self.ratio_height(id, w).unwrap_or(nh);
                (w, self.limit_height(id, tall, base_h, Some(tall)))
            }
            (None, Some(h)) => (self.ratio_width(id, h).unwrap_or(nw), h),
            (None, None) => {
                let Some(_) = self.ratio(id) else { return (nw, clamp(self, nh)) };
                let wide = match (natural.w, natural.h) {
                    (Some(_), _) => nw,
                    (_, Some(_)) => self.ratio_width(id, nh).unwrap(),
                    // Znane są same proporcje, więc obraz wypełnia miejsce.
                    _ => base_w.map_or(nw, |b| (b - self.tree.boxes[id].margin.h()).max(extra.0)),
                };
                // Najpierw granice szerokości, potem wysokości: tak wychodzi tabela z CSS 2.1, 10.4.
                let wide = base_w.map_or(wide, |b| self.limit_width(id, wide, b));
                let tall = self.ratio_height(id, wide).unwrap();
                let limited = clamp(self, tall);
                if limited == tall { (wide, tall) } else { (self.ratio_width(id, limited).unwrap(), limited) }
            }
        }
    }

    /// Czy element pisze w poprzek otoczenia.
    pub(crate) fn across(&self, id: Id) -> bool {
        matches!(self.tree.boxes[id].kind, Kind::Turn(Turn { swap: true, .. }))
    }
}
