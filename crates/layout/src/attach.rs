//! Elementy wyjęte z przepływu, których miejsce zależy od kotwicy albo od `align-self` i `justify-self`.
//!
//! Kotwica musi mieć już ostateczne położenie na ekranie, więc takie elementy czekają na koniec układu całej strony.
//! Obliczenia idą w osiach ekranu, a wynik wraca do obszaru pisma, w którym leży element.

use crate::{
    block::{Anchor, Layout},
    inline::Frag,
    tree::{Id, Kind, Tree},
    turn::{Space, grows_back, recast},
};
use rf_css::{
    Style,
    anchor::{Edge, Extent, Order, Reach, Reference, Target, Want},
    style::{Align, Overflow, Position, Size},
};
use rf_dom::NodeId;
use std::{cell::Cell, rc::Rc};

type Area = (f32, f32, f32, f32);

fn join(a: Area, b: Area) -> Area {
    let (x, y) = (a.0.min(b.0), a.1.min(b.1));
    (x, y, (a.0 + a.2).max(b.0 + b.2) - x, (a.1 + a.3).max(b.1 + b.3) - y)
}

/// O ile przewinięto treść elementu, a dla `None` stronę.
pub type ScrolledOf<'a> = &'a dyn Fn(Option<NodeId>) -> (f32, f32);

/// Element, który czeka na swoją kolej, i stan przejścia `finish` z jego miejsca w drzewie.
pub(crate) struct Later {
    id: Id,
    parent: (f32, f32),
    area: Area,
    cb: Area,
    positioned: bool,
    around: crate::block::Around,
    fixed: Option<Area>,
    space: Option<Space>,
}

/// Miejsce w jednej osi wyznaczone przez wyrównanie.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Spot {
    /// Część wolnego miejsca przed elementem.
    part: f32,
    /// Środek kotwicy.
    center: Option<f32>,
    /// Po której stronie zaczyna się oś: 0 albo 1.
    start: f32,
    safe: bool,
}

impl Spot {
    /// Początek pudełka długości `size` w polu `room`. Gdy się nie mieści, przesuwa się w granicach obszaru odniesienia `bounds`.
    pub fn place(&self, size: f32, room: (f32, f32), bounds: (f32, f32)) -> f32 {
        let free = room.1 - room.0 - size;
        if free < 0.0 && self.safe {
            return room.0 + self.start * free;
        }
        let at = self.center.map_or(room.0 + self.part * free, |c| c - size / 2.0);
        let (a, b) = if free >= 0.0 { room } else { (room.0.min(bounds.0), room.1.max(bounds.1)) };
        if size > b - a { a + self.start * (b - a - size) } else { at.min(b - size).max(a) }
    }
}

/// Element przesuwa się razem ze swoją kotwicą, gdy ta leży w przewijanym obszarze.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Follow {
    pub anchor: Id,
    /// Jej prostokąt na nieprzewiniętej stronie.
    pub rect: Area,
    /// O ile przewijanie przesuwało kotwicę względem elementu w chwili układania.
    pub from: (f32, f32),
    /// Czy po dalszym przewinięciu lepsze może być inne miejsce.
    pub picky: bool,
    pub x: bool,
    pub y: bool,
    /// Czy znika razem z kotwicą, która wyszła poza widoczną część przewijanego obszaru.
    pub visible: bool,
}

/// Gotowe do ułożenia wartości jednego miejsca, głównego albo zapasowego.
struct Plan {
    /// Styl w osiach ekranu, już bez odwołań do kotwic.
    style: Rc<Style>,
    area: Area,
    bounds: Area,
    spots: [Option<Spot>; 2],
    follow: Option<Follow>,
    /// Brakuje kotwicy, do której się odwołuje.
    missing: bool,
}

/// Drzewo widziane od dołu.
#[derive(Default)]
pub(crate) struct Paths {
    parents: Vec<Id>,
    /// Miejsce w kolejności dokumentu.
    order: Vec<usize>,
    /// Pudełka z `anchor-name` w tej kolejności.
    named: Vec<Id>,
}

impl Paths {
    fn of(tree: &Tree) -> Paths {
        let mut p = Paths { parents: tree.parents(), order: vec![0; tree.boxes.len()], named: vec![] };
        let (mut stack, mut n) = (vec![tree.root], 0);
        while let Some(id) = stack.pop() {
            n += 1;
            p.order[id] = n;
            let b = &tree.boxes[id];
            if b.style.rare.anchor_name.is_some() && !matches!(b.kind, Kind::Text(_)) {
                p.named.push(id);
            }
            stack.extend(b.children.iter().rev());
        }
        p
    }

    /// Pudełko i wszystko nad nim.
    fn up(&self, id: Id) -> impl Iterator<Item = Id> {
        std::iter::successors(Some(id), |&i| Some(self.parents[i]).filter(|&p| p != i))
    }
}

/// Differences up to this one come from rounding and decide nothing. Chrome counts in steps of 1/64 pixel, and this is one and
/// a half of them: a round number like 0.05 can be exactly how far an element sticks out, and then the rounding decides.
pub(crate) const SLACK: f32 = 1.5 / 64.0;

/// Styl, którego nie da się policzyć w zwykłym przejściu.
fn waits(s: &Style) -> bool {
    let set = |a: Align| !matches!(a, Align::Auto | Align::Normal);
    s.attached() || (set(s.align_self) || set(s.justify_self)) && (s.top != Size::Auto && s.bottom != Size::Auto || s.left != Size::Auto && s.right != Size::Auto)
}

impl Layout<'_> {
    /// Czy element ma czekać na koniec układu strony.
    pub(crate) fn waits(&self, id: Id) -> bool {
        waits(&self.tree.boxes[id].style)
    }

    pub(crate) fn postpone(&mut self, id: Id, parent: (f32, f32), area: Area, cb: Area, positioned: bool) {
        self.later.push(Later { id, parent, area, cb, positioned, around: self.around, fixed: self.fixed, space: self.space });
    }

    /// Kończy układ poddrzewa razem z elementami, które czekały na kotwice.
    pub(crate) fn finish_all(&mut self, id: Id, parent: (f32, f32), cb: Area, positioned: bool) {
        self.finish(id, parent, cb, positioned);
        self.finish_waiting();
    }

    pub(crate) fn finish_waiting(&mut self) {
        if self.later.is_empty() {
            return;
        }
        self.paths = Paths::of(&self.tree);
        let mut queue = self.in_order();
        while let Some(l) = queue.pop() {
            self.waiting.remove(&l.id);
            (self.around, self.fixed, self.space) = (l.around, l.fixed, l.space);
            self.layout_out_of_flow(l.id, l.parent, l.area, l.positioned);
            self.finish_placed(l.id, l.cb);
            // Elementy z jego wnętrza stoją w dokumencie przed resztą kolejki.
            queue.extend(self.in_order());
        }
    }

    /// Czekające elementy od ostatniego w dokumencie.
    fn in_order(&mut self) -> Vec<Later> {
        let mut out = std::mem::take(&mut self.later);
        out.sort_by_key(|l| std::cmp::Reverse(self.paths.order[l.id]));
        self.waiting.extend(out.iter().map(|l| l.id));
        out
    }

    /// Styl pudełka w osiach ekranu.
    fn upright(&self, id: Id) -> &Rc<Style> {
        self.turned.original.get(&id).unwrap_or(&self.tree.boxes[id].style)
    }

    /// Pudełko, które jest obszarem odniesienia elementu wyjętego z przepływu. `None` to okno.
    fn holder(&self, id: Id) -> Option<Id> {
        let fixed = self.tree.boxes[id].style.position == Position::Fixed;
        self.paths.up(id).skip(1).find(|&p| {
            let b = &self.tree.boxes[p];
            !matches!(b.kind, Kind::Text(_)) && if fixed { b.style.anchors_fixed() } else { b.style.anchors() }
        })
    }

    /// Prostokąt gotowego pudełka na ekranie.
    fn screen_rect(&self, id: Id) -> Option<Area> {
        let b = &self.tree.boxes[id];
        if b.kind == Kind::Inline {
            let lines = self.paths.up(id).find(|&p| self.tree.boxes[p].kind == Kind::Lines)?;
            let turn = self.tree.turn(lines);
            let frags = self.tree.boxes[lines].lines.iter().flat_map(|l| &l.frags);
            return frags.filter_map(|f| if let &Frag::Box { owner, x, y, w, h, .. } = f { (owner == id).then(|| turn.rect((x, y, w, h))) } else { None }).reduce(join);
        }
        match self.tree.pieces.get(&id) {
            Some(p) => p.iter().map(|p| (b.x + p.x, b.y + p.y, p.w, p.h)).reduce(join),
            None => Some((b.x, b.y, b.w, b.h)),
        }
    }

    /// Treść przewijanego obszaru odniesienia, bez elementów wyjętych z przepływu.
    fn scrollable(&self, id: Id, holder: Option<Id>) -> Option<Area> {
        let free = |i: Id| { let s = &self.tree.boxes[i].style; !s.overflow_hidden() };
        let top = match holder {
            Some(h) if h != self.tree.page() => Some(h).filter(|&h| !free(h) && self.tree.boxes[h].style.overflow_x != Overflow::Clip)?,
            _ if self.tree.boxes[id].style.position == Position::Fixed => return None,
            _ => self.tree.root,
        };
        let mut stack: Vec<Id> = self.tree.boxes[top].children.clone();
        let mut out: Option<Area> = (top == self.tree.root).then(|| self.screen_rect(top)).flatten();
        while let Some(i) = stack.pop() {
            let b = &self.tree.boxes[i];
            if self.tree.is_out_of_flow(i) || matches!(b.kind, Kind::Text(_) | Kind::Break) {
                continue;
            }
            if b.kind != Kind::Inline {
                let m = &b.margin;
                let r = (b.x - m.left.max(0.0), b.y - m.top.max(0.0), b.w + m.left.max(0.0) + m.right.max(0.0), b.h + m.top.max(0.0) + m.bottom.max(0.0));
                out = Some(out.map_or(r, |o| join(o, r)));
            }
            if free(i) {
                stack.extend(&b.children);
            }
        }
        out
    }

    /// O ile przewinięto wszystko, w czym leży pudełko.
    fn scroll_of(&self, id: Id) -> (f32, f32) {
        let (mut at, mut sum) = (id, (0.0, 0.0));
        let page = self.tree.page();
        loop {
            let out = self.tree.is_out_of_flow(at);
            let next = if out { self.holder(at) } else { Some(self.paths.parents[at]).filter(|&p| p != at) };
            let Some(p) = next else {
                let window = if out && self.tree.boxes[at].style.position == Position::Fixed { (0.0, 0.0) } else { (self.scrolled)(None) };
                return (sum.0 + window.0, sum.1 + window.1);
            };
            let b = &self.tree.boxes[p];
            if let Some(n) = b.node.filter(|_| b.style.scrolls() && p != page) {
                let by = (self.scrolled)(Some(n));
                sum = (sum.0 + by.0, sum.1 + by.1);
            }
            at = p;
        }
    }

    /// Element, do którego przyczepia się `id`, gdy nie podano nazwy: źródło pseudoelementu albo przycisk otwierający okienko.
    fn implicit(&self, id: Id) -> Option<Id> {
        let Some(n) = self.tree.boxes[id].node else {
            return self.paths.up(id).skip(1).find(|&p| self.tree.boxes[p].node.is_some());
        };
        let name = self.doc.attr(n, "id").filter(|_| self.doc.attr(n, "popover").is_some())?;
        let opens = |b: &crate::tree::Box| b.node.is_some_and(|n| self.doc.attr(n, "popovertarget") == Some(name));
        self.tree.boxes.iter().position(opens)
    }

    /// Czy element `id` z obszarem odniesienia `holder` może użyć kotwicy, czyli czy jej położenie nie zależy od niego.
    fn acceptable(&self, id: Id, holder: Option<Id>, anchor: Id) -> bool {
        let out = |i: Id| self.tree.is_out_of_flow(i);
        let (mut at, mut last) = (anchor, anchor);
        loop {
            if Some(at) == holder {
                break;
            }
            last = at;
            let next = if out(at) { self.holder(at) } else { Some(self.paths.parents[at]).filter(|&p| p != at) };
            match next {
                Some(p) => at = p,
                None if holder.is_none() => break,
                None => return false,
            }
        }
        // Not laid out yet, so it has no place.
        if self.paths.up(anchor).any(|p| self.waiting.contains(&p)) {
            return false;
        }
        // Element na wierzchu strony układa się po całej reszcie.
        let level = |i: Id| (self.tree.boxes[i].style.z_index == Some(i32::MAX), self.paths.order[i]);
        anchor != holder.unwrap_or(usize::MAX) && last != id && (!out(last) || level(last) < level(id))
    }

    /// Ostatnia pasująca kotwica o podanej nazwie.
    fn find_anchor(&self, id: Id, holder: Option<Id>, name: &Rc<str>) -> Option<Id> {
        self.paths.named.iter().rev().copied().find(|&a| {
            let own = self.tree.boxes[a].style.rare.anchor_name.iter().flat_map(|l| l.iter()).any(|n| n == name);
            let scoped = |i: Id| match self.tree.boxes[i].style.rare.anchor_scope.as_deref() {
                None => false,
                Some(Reach::All) => true,
                Some(Reach::Names(l)) => l.contains(name),
            };
            let scope = |i: Id| self.paths.up(i).find(|&s| scoped(s));
            own && scope(a) == scope(id) && self.acceptable(id, holder, a)
        })
    }

    /// Układa element w pierwszym miejscu, w którym się mieści. `area` to jego obszar odniesienia.
    /// `bounds` to ten sam obszar bez uwzględnienia linii siatki.
    pub(crate) fn attach(&mut self, id: Id, area: Area, bounds: Area, flow: &dyn Fn(Option<&Anchor>, (f32, f32), (f32, f32), (f32, f32)) -> (f32, f32)) {
        let base = self.upright(id).clone();
        self.tree.given.entry(id).or_insert_with(|| base.clone());
        let space = self.space.unwrap_or_default();
        let screen = [area, bounds].map(|a| space.rect(a));
        let holder = self.holder(id);
        let mode = self.tree.boxes[id].style.writing_mode;
        let options = [base.clone()].into_iter().chain(base.rare.options.iter().flat_map(|l| l.iter().cloned()));
        let plans: Vec<Plan> = options.map(|s| self.resolve(id, &s, screen, holder)).collect();
        let mut turns: Vec<usize> = (0..plans.len()).collect();
        let room = |p: &Plan| {
            let get = |z: &Size, base: f32| if let Size::Len(l) = z { l.resolve(base) } else { 0.0 };
            let s = &p.style;
            (p.area.2 - get(&s.left, p.area.2) - get(&s.right, p.area.2), p.area.3 - get(&s.top, p.area.3) - get(&s.bottom, p.area.3))
        };
        let wide = |along: bool| along != self.container_style(holder).writing_mode.vertical();
        let by_width = match base.rare.try_order {
            Order::Normal => None,
            Order::Width => Some(true),
            Order::Height => Some(false),
            Order::Inline => Some(wide(true)),
            Order::Block => Some(wide(false)),
        };
        if let Some(w) = by_width {
            let size = |i: &usize| if w { room(&plans[*i]).0 } else { room(&plans[*i]).1 };
            // Of places with as much room the first one wins, however their coordinates were rounded.
            let mut left = std::mem::take(&mut turns);
            while !left.is_empty() {
                let most = left.iter().map(size).fold(f32::MIN, f32::max);
                let next = left.iter().position(|i| size(i) >= most - SLACK).unwrap_or(0);
                turns.push(left.remove(next));
            }
        }
        let inverse = space.inverse();
        let start = (self.tree.boxes[id].x, self.tree.boxes[id].y);
        let run = |l: &mut Self, i: usize| {
            let p = &plans[i];
            l.tree.boxes[id].style = if l.tree.vertical { Rc::new(recast(&p.style, mode)) } else { p.style.clone() };
            let b = &mut l.tree.boxes[id];
            (b.intrinsic, b.x, b.y) = (None, start.0, start.1);
            if plans.len() > 1 {
                // What is known about the box belongs to another of its styles.
                b.key = 0;
                l.tree.notes.sizes.retain(|k, _| k.0 != id);
                l.tree.notes.lasts.retain(|k, _| k.0 != id);
            }
            let [x, y] = p.spots;
            let spots = inverse.spots([x, y]);
            l.layout_absolute(id, inverse.rect(p.area), inverse.rect(p.bounds), spots, flow)
        };
        let fit = turns.iter().copied().find(|&i| run(self, i));
        let chosen = fit.unwrap_or(0);
        if fit.is_none() && turns.len() > 1 {
            run(self, 0);
        }
        let p = &plans[chosen];
        if self.tree.vertical {
            self.turned.original.insert(id, p.style.clone());
        }
        let want = p.style.rare.position_visibility;
        if want.anchor_valid && p.missing || want.no_overflow && fit.is_none() {
            self.tree.unseen.insert(id);
        }
        if let Some(f) = p.follow {
            self.tree.followers.insert(id, Follow { picky: plans.len() > 1 || base.rare.position_area.is_some() || want.no_overflow, ..f });
        }
    }

    fn container_style(&self, holder: Option<Id>) -> Rc<Style> {
        self.upright(holder.unwrap_or(self.tree.root)).clone()
    }

    fn resolve(&self, id: Id, s: &Rc<Style>, [mut cb, mut bounds]: [Area; 2], holder: Option<Id>) -> Plan {
        let outer = self.container_style(holder);
        let default = match s.target() {
            Target::Name(n) => self.find_anchor(id, holder, &n),
            Target::Auto => self.implicit(id).filter(|&a| self.acceptable(id, holder, a)),
            _ => None,
        };
        let own = self.scroll_of(id);
        let drift = |a: Id| { let s = self.scroll_of(a); (own.0 - s.0, own.1 - s.1) };
        let rect = |a: Id| self.screen_rect(a).map(|r| { let d = drift(a); (r.0 + d.0, r.1 + d.1, r.2, r.3) });
        let main = default.and_then(rect);
        let zones = s.rare.position_area.filter(|_| main.is_some());
        let ends = |r: Area, horizontal: bool| if horizontal { (r.0, r.0 + r.2) } else { (r.1, r.1 + r.3) };
        let backs = |own: bool| if own { grows_back(s) } else { grows_back(&outer) };
        let back = |own: bool, horizontal: bool| if horizontal { backs(own).0 } else { backs(own).1 };
        let mut bands = [None; 2];
        if zones.is_some()
            && let Some(all) = self.scrollable(id, holder)
        {
            // W przewijanym pudełku siatka obejmuje całą jego treść, a nie tylko widoczną część.
            let same = cb == bounds;
            bounds = join(bounds, all);
            cb = if same { bounds } else { cb };
        }
        let mut area = cb;
        if let (Some(zones), Some(a)) = (zones, main) {
            for z in zones {
                let horizontal = z.horizontal(if z.own { s.writing_mode } else { outer.writing_mode });
                let b = if z.flow && back(z.own, horizontal) { (2 - z.bands.1, 2 - z.bands.0) } else { z.bands };
                bands[usize::from(!horizontal)] = Some(b);
                let ((c0, c1), (a0, a1)) = (ends(cb, horizontal), ends(a, horizontal));
                let rails = [c0.min(a0), a0, a1, c1.max(a1)];
                let (from, to) = (rails[b.0 as usize], rails[b.1 as usize + 1]);
                if horizontal { (area.0, area.2) = (from, to - from) } else { (area.1, area.3) = (from, to - from) }
            }
        }
        // Which axes depend on the default anchor. `span-all` takes the whole area, wherever the anchor is.
        let by_zone = |i: usize| bands[i].is_some_and(|b| b != (0, 2));
        let (tied, missing) = (Cell::new((by_zone(0), by_zone(1))), Cell::new(s.rare.position_area.is_some() && main.is_none()));
        // `side` to krawędź, której dotyczy właściwość: góra, prawo, dół, lewo.
        let find = |r: &Reference, horizontal: bool, side: Option<usize>| -> Option<f32> {
            let target = match &r.name {
                Some(n) => self.find_anchor(id, holder, n),
                None => default,
            };
            let Some((target, a)) = target.and_then(|t| Some((t, rect(t)?))) else {
                missing.set(true);
                return None;
            };
            match r.want {
                Want::Extent(e) => {
                    let wide = match e {
                        Extent::Same => horizontal,
                        Extent::Width => true,
                        Extent::Height => false,
                        Extent::Flow(along, own) => along != if own { s.writing_mode } else { outer.writing_mode }.vertical(),
                    };
                    Some(if wide { a.2 } else { a.3 })
                }
                Want::Edge(e) => {
                    let side = side?;
                    let ((a0, a1), (c0, c1)) = (ends(a, horizontal), ends(area, horizontal));
                    let far = matches!(side, 1 | 2);
                    let at = match e {
                        Edge::Left | Edge::Right if !horizontal => return None,
                        Edge::Top | Edge::Bottom if horizontal => return None,
                        Edge::Left | Edge::Top => a0,
                        Edge::Right | Edge::Bottom => a1,
                        Edge::Inside => if far { a1 } else { a0 },
                        Edge::Outside => if far { a0 } else { a1 },
                        Edge::Part(p, own) => a0 + (a1 - a0) * if back(own, horizontal) { 1.0 - p } else { p },
                    };
                    if Some(target) == default {
                        let (x, y) = tied.get();
                        tied.set((x || horizontal, y || !horizontal));
                    }
                    Some(if far { c1 - at } else { at - c0 })
                }
            }
        };
        let mut new = (**s).clone();
        let attach = |z: &mut Size, horizontal: bool, side: Option<usize>, fail: Size| {
            if let Size::Len(l) = &*z && l.anchored() {
                *z = l.attach(&|r| find(r, horizontal, side)).map_or(fail, Size::Len);
            }
        };
        for (i, z) in [&mut new.top, &mut new.right, &mut new.bottom, &mut new.left].into_iter().enumerate() {
            attach(z, i % 2 == 1, Some(i), Size::Auto);
        }
        let zero = Size::Len(rf_css::Len::ZERO);
        for (i, z) in [&mut new.margin_top, &mut new.margin_right, &mut new.margin_bottom, &mut new.margin_left].into_iter().enumerate() {
            attach(z, i % 2 == 1, None, zero.clone());
        }
        for (i, z) in [&mut new.width, &mut new.height, &mut new.min_width, &mut new.min_height, &mut new.max_width, &mut new.max_height].into_iter().enumerate() {
            attach(z, i % 2 == 0, None, Size::Auto);
        }
        let mut spots = [None; 2];
        for (i, spot) in spots.iter_mut().enumerate() {
            let horizontal = i == 0;
            let align = if horizontal == outer.writing_mode.vertical() { s.align_self } else { s.justify_self };
            let centered = align == Align::AnchorCenter && main.is_some();
            let own_size = if horizontal { &new.width } else { &new.height };
            let fills = *own_size == Size::Auto && self.tree.boxes[id].kind != Kind::Replaced;
            let start = back(false, horizontal);
            let at = |end: bool, back: bool| Some((f32::from(u8::from(end != back)), None, false));
            let middle = main.map(|a| { let (a, b) = ends(a, horizontal); (a + b) / 2.0 });
            let found = match align {
                Align::Auto | Align::Normal => bands[i].and_then(|b| match b {
                    (1, 1) => Some((0.5, None, false)),
                    (0, 2) => Some((0.5, middle, false)),
                    (from, _) => at(from == 0, false),
                }),
                Align::Stretch if fills => None,
                Align::AnchorCenter => Some((0.5, middle, false)),
                Align::Center => Some((0.5, None, false)),
                Align::SafeCenter => Some((0.5, None, true)),
                Align::End | Align::FlexEnd | Align::FlowEnd | Align::LastBaseline => at(true, start),
                Align::SafeEnd | Align::SafeFlexEnd => at(true, start).map(|v| (v.0, None, true)),
                Align::SelfStart => at(false, back(true, horizontal)),
                Align::SelfEnd => at(true, back(true, horizontal)),
                Align::Left if horizontal => at(false, false),
                Align::Right if horizontal => at(true, false),
                _ => at(false, start),
            };
            let one_side = |a: &Size, b: &Size| match (*a == Size::Auto, *b == Size::Auto) {
                (false, true) => at(false, false),
                (true, false) => at(true, false),
                _ => None,
            };
            // Gdy podano jedną krawędź, element trzyma się właśnie jej.
            let stuck = if horizontal { one_side(&new.left, &new.right) } else { one_side(&new.top, &new.bottom) };
            let found = stuck.filter(|_| bands[i].is_some() && matches!(align, Align::Auto | Align::Normal)).or(found);
            let (from, to, m) = if horizontal { (&mut new.left, &mut new.right, [&mut new.margin_left, &mut new.margin_right]) } else { (&mut new.top, &mut new.bottom, [&mut new.margin_top, &mut new.margin_bottom]) };
            if bands[i].is_some() || centered {
                for z in [&mut *from, &mut *to].into_iter().chain(m).filter(|z| **z == Size::Auto) {
                    *z = zero.clone();
                }
                if centered {
                    let (x, y) = tied.get();
                    tied.set((x || horizontal, y || !horizontal));
                }
            } else if m.into_iter().any(|m| *m == Size::Auto) {
                // Marginesy `auto` zabierają całe wolne miejsce.
                continue;
            }
            *spot = found.filter(|_| *from != Size::Auto && *to != Size::Auto).map(|(part, center, safe)| Spot { part, center, start: f32::from(u8::from(start)), safe });
        }
        let (x, y) = tied.get();
        let follow = default.zip(main).map(|(anchor, rect)| Follow { anchor, rect, from: drift(anchor), picky: false, x, y, visible: s.rare.position_visibility.anchor_visible });
        Plan { style: Rc::new(new), area, bounds, spots, follow, missing: missing.get() }
    }
}

impl Space {
    /// Wyrównanie z osi ekranu w osiach obszaru. `self` prowadzi z ekranu do obszaru.
    fn spots(self, [x, y]: [Option<Spot>; 2]) -> [Option<Spot>; 2] {
        let point = self.point((x.and_then(|s| s.center).unwrap_or(0.0), y.and_then(|s| s.center).unwrap_or(0.0)));
        let (x, y) = if self.turn.swap { (y, x) } else { (x, y) };
        let one = |s: Option<Spot>, at: f32, flip: bool| {
            let turn = |p: f32| if flip { 1.0 - p } else { p };
            s.map(|s| Spot { part: turn(s.part), start: turn(s.start), center: s.center.map(|_| at), ..s })
        };
        [one(x, point.0, self.turn.flips(true)), one(y, point.1, self.turn.flips(false))]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wyrownanie_przy_przepelnieniu() {
        let s = Spot { part: 0.5, center: None, start: 0.0, safe: false };
        // Mieści się, wystaje z pola, ale nie z obszaru odniesienia, i wreszcie nie mieści się nigdzie.
        assert_eq!(s.place(20.0, (100.0, 200.0), (0.0, 400.0)), 140.0);
        assert_eq!(s.place(120.0, (0.0, 100.0), (0.0, 400.0)), 0.0);
        assert_eq!(s.place(500.0, (100.0, 200.0), (0.0, 400.0)), 0.0);
        assert_eq!(Spot { center: Some(190.0), ..s }.place(40.0, (100.0, 200.0), (0.0, 400.0)), 160.0);
        assert_eq!(Spot { safe: true, ..s }.place(120.0, (100.0, 200.0), (0.0, 400.0)), 100.0);
    }
}
