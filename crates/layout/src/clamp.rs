//! `line-clamp`: treść za punktem ucięcia znika i nie zajmuje miejsca, a wiersz tuż przed nim dostaje wielokropek.
//!
//! Punkty ucięcia numerujemy w kolejności układania. Pierwszy układ je liczy, a jeśli treść się nie mieści,
//! drugi zatrzymuje się w wybranym. Dzięki temu zagnieżdżone bloki, marginesy i ramki nie mają osobnych reguł.

use crate::{
    block::Layout,
    tree::{Id, Kind, Widget},
};
use rf_css::style::{Continue, Position};
use std::rc::Rc;

/// Stan układania treści jednego pudełka z `line-clamp`.
#[derive(Default)]
pub(crate) struct Clamp {
    pub owner: Id,
    /// Ułożone wiersze.
    pub lines: usize,
    /// Czy ostatnią ułożoną rzeczą jest wiersz.
    pub after: bool,
    /// Punkty ucięcia: ile wierszy jest przed każdym i czy tuż przed nim kończy się wiersz.
    points: Vec<(usize, bool)>,
    /// Wybrany punkt i numer wiersza z wielokropkiem.
    cut: Option<(usize, Option<usize>)>,
    /// Czy układanie minęło wybrany punkt.
    done: bool,
    /// Czy wyrównywać wiersze (`text-wrap: balance`). Punkt ucięcia wybiera się bez tego. `uneven` mówi, że było co wyrównać.
    pub even: bool,
    pub uneven: bool,
    hidden: Vec<Id>,
}

impl Clamp {
    /// Ile wierszy, które zaraz powstaną, zostanie razem z tym, który dostanie wielokropek.
    pub fn kept(&self) -> Option<usize> {
        self.cut?.1?.checked_sub(self.lines).filter(|n| *n > 0)
    }
}

impl Layout<'_> {
    /// Czy pudełko ucina swoją treść po kilku wierszach. Kolumny tego nie robią.
    pub(crate) fn clamps(&self, id: Id) -> bool {
        let b = &self.tree.boxes[id];
        b.style.rare.carry != Continue::Normal && matches!(b.kind, Kind::Block | Kind::Lines) && matches!(b.widget, Widget::None | Widget::Button) && !b.style.multicol()
    }

    /// Shows everything hidden in a box. What a box inside has hidden itself only its own layout can hide again.
    pub(crate) fn show(&mut self, id: Id) -> bool {
        let mut some = std::mem::take(&mut self.tree.boxes[id].clamped);
        for i in 0..self.tree.boxes[id].children.len() {
            some |= self.show(self.tree.boxes[id].children[i]);
        }
        if some {
            self.tree.boxes[id].key = 0;
        }
        some
    }

    /// Mija punkt ucięcia. Zwraca, czy dalsza treść jest ukryta.
    pub(crate) fn clamp_point(&mut self) -> bool {
        let Some(c) = &mut self.clamp else { return false };
        if !c.done {
            c.points.push((c.lines, c.after));
            c.done = c.cut.is_some_and(|k| k.0 + 1 == c.points.len());
        }
        c.done
    }

    pub(crate) fn clamped(&self) -> bool {
        self.clamp.as_ref().is_some_and(|c| c.done)
    }

    /// Ukrywa pudełko leżące za punktem ucięcia.
    pub(crate) fn suppress(&mut self, id: Id) {
        if let Some(c) = &mut self.clamp {
            c.hidden.push(id);
            self.tree.boxes[id].clamped = true;
        }
    }

    /// Wielokropek dla wiersza, który teraz powstaje.
    pub(crate) fn block_ellipsis(&self, id: Id) -> Option<Rc<str>> {
        let c = self.clamp.as_ref()?;
        let here = !c.done && c.cut?.1? == c.lines + 1;
        self.tree.boxes[id].style.rare.block_ellipsis.clone().filter(|_| here)
    }

    /// How much of the line the ellipsis takes before the text is broken. With the old `-webkit-line-clamp` nothing: browsers
    /// break the line as if there were no ellipsis and then cut letters off its end, like `text-overflow`.
    pub(crate) fn reserve(&self, mark: f32) -> f32 {
        let old = self.clamp.as_ref().is_some_and(|c| self.tree.boxes[c.owner].style.rare.carry == Continue::Legacy);
        if old { 0.0 } else { mark }
    }

    /// Układa treść pudełka z `line-clamp`. `limit` to miejsce, w którym ma się zmieścić przy `auto`.
    pub(crate) fn layout_clamped(&mut self, id: Id, limit: Option<f32>, flow: &mut dyn FnMut(&mut Self) -> f32) -> f32 {
        self.show(id);
        let (most, auto) = self.tree.boxes[id].style.rare.max_lines;
        let mut run = |l: &mut Self, cut, even| {
            l.clamp = Some(Clamp { owner: id, cut, even, ..Clamp::default() });
            l.clamp_point();
            let height = flow(l);
            let c = l.clamp.take().unwrap_or_default();
            c.hidden.iter().for_each(|&h| l.tree.boxes[h].clamped = false);
            l.struts.get_mut().age += 1;
            (height, c)
        };
        let (height, all) = run(self, None, false);
        let points = all.points;
        let cut = |k: usize| (k, points[k].1.then_some(points[k].0));
        let limit = limit.filter(|_| auto);
        let mut best = points.iter().position(|p| most > 0 && p.0 >= most as usize);
        if let Some(limit) = limit.filter(|l| height > l + 0.01) {
            // Wysokość rośnie z każdym punktem, więc ostatni, przy którym treść się mieści, znajduje połowienie.
            let (mut low, mut high) = (0, best.map_or(points.len(), |b| b + 1));
            while high - low > 1 {
                let mid = (low + high) / 2;
                if run(self, Some(cut(mid)), false).0 <= limit + 0.01 { low = mid } else { high = mid }
            }
            best = Some(low);
        }
        let (mut height, mut last) = if best.is_some() { run(self, best.map(cut), false) } else { (height, Clamp { uneven: all.uneven, ..Clamp::default() }) };
        if last.uneven {
            // Wyrównane wiersze bywają wyższe, więc czasem trzeba uciąć wcześniej.
            loop {
                (height, last) = run(self, best.map(cut), true);
                let earlier = best.unwrap_or(points.len()).checked_sub(1);
                if earlier.is_none() || limit.is_none_or(|l| height <= l + 0.01) {
                    break;
                }
                best = earlier;
            }
        }
        for h in last.hidden {
            self.hide(h, false, false);
        }
        self.struts.get_mut().age += 1;
        height
    }

    /// Ukrywa pudełko z potomkami. Zostają te, które odnoszą się do widocznego przodka.
    /// `holds` i `pins` mówią, czy wśród ukrytych jest już punkt odniesienia dla `absolute` i `fixed`.
    pub(crate) fn hide(&mut self, id: Id, holds: bool, pins: bool) {
        let s = &self.tree.boxes[id].style;
        let free = match s.position {
            Position::Absolute => !holds,
            Position::Fixed => !pins,
            _ => false,
        };
        if free || s.top_element {
            return;
        }
        let (holds, pins) = (holds || s.anchors(), pins || s.anchors_fixed());
        self.tree.boxes[id].clamped = true;
        for i in 0..self.tree.boxes[id].children.len() {
            self.hide(self.tree.boxes[id].children[i], holds, pins);
        }
    }
}
