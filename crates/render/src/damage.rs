//! Co się zmieniło między klatkami. Polecenia obu klatek porównujemy wprost i odmalowujemy tylko miejsca, w których się różnią.

use crate::{
    list::List,
    raster::{Content, Mark, Op, OpKind, Seen, View, waits},
    shape::Rect,
};
use rf_layout::Id;
use std::ops::Range;

/// Prostokąt w pikselach obrazu: lewa krawędź, góra, szerokość i wysokość.
pub type Patch = [usize; 4];

/// The most separate places. Each one costs a pass over all the commands.
const MANY: usize = 24;

/// Poprzednia klatka: z niej wiadomo, czego nie trzeba malować od nowa.
pub struct Last {
    pub ops: Vec<Op>,
    /// Parts of the list: their items and the commands made from them.
    pub groups: Vec<(Range<usize>, Range<usize>)>,
    pub seen: Vec<Seen>,
    pub size: (usize, usize),
    pub background: u32,
    /// Wydanie pamięci glifów, bo polecenia wskazują glify numerami.
    pub glyphs: u64,
    pub key: Option<Key>,
    pub stamp: u64,
    /// How far the page was scrolled, in whole pixels.
    pub scroll: (f32, f32),
}

/// To, od czego poza grupami listy zależą polecenia. Gdy się nie zmieniło, wystarczy przeliczyć ruszone grupy.
#[derive(PartialEq)]
pub struct Key {
    issue: u64,
    scroll: (f32, f32),
    scale: f32,
    marks: Vec<Mark>,
    caret: Option<(Id, Rect)>,
}

impl Key {
    /// `None`, gdy brakuje jeszcze pikseli obrazów albo na stronie jest płótno lub ramka: te zmieniają się same.
    pub fn new(list: &List, v: &View) -> Option<Key> {
        (v.whole && !list.fluid).then(|| Key { issue: list.issue, scroll: v.scroll, scale: v.scale, marks: v.marks.to_vec(), caret: v.caret })
    }
}

/// Zamienia ruszone miejsca na rozłączne prostokąty do odmalowania. `None`, gdy to większość obrazu.
pub fn patches(mut found: Vec<Rect>, new: &[Op], screen: &Rect) -> Option<Vec<Patch>> {
    // Filtr tła czyta wszystko, co pod nim leży, więc jego obszar maluje się w całości.
    loop {
        merge(&mut found);
        let mut grown = false;
        for op in new.iter().filter(|o| waits(o)) {
            let area = pixels(&op.bounds.and(screen));
            for r in found.iter_mut().filter(|r| !r.and(&area).is_empty()) {
                let all = r.or(&area);
                grown |= std::mem::replace(r, all) != all;
            }
        }
        if !grown {
            break;
        }
    }
    let total: f32 = found.iter().map(area).sum();
    (total < area(screen) * 0.6).then(|| found.iter().map(|r| [r.x0 as usize, r.y0 as usize, r.w() as usize, r.h() as usize]).collect())
}

fn area(r: &Rect) -> f32 {
    r.w() * r.h()
}

/// Najmniejszy obszar z pełnych pikseli.
pub fn pixels(r: &Rect) -> Rect {
    Rect { x0: r.x0.floor(), y0: r.y0.floor(), x1: r.x1.ceil(), y1: r.y1.ceil() }
}

/// Dopisuje miejsca, w których polecenia się różnią.
pub fn changed(old: &[Op], new: &[Op], clip: &Rect, out: &mut Vec<Rect>) {
    let mut add = |o: &Op| {
        let r = o.bounds.and(&o.clip).and(clip);
        if !r.is_empty() {
            out.push(pixels(&r));
        }
    };
    if old.len() != new.len() {
        // Coś przybyło albo ubyło: porównujemy od początku i od końca, a środek maluje się od nowa.
        let head = old.iter().zip(new).take_while(|(a, b)| a == b).count();
        let tail = old[head..].iter().rev().zip(new[head..].iter().rev()).take_while(|(a, b)| a == b).count();
        old[head..old.len() - tail].iter().chain(&new[head..new.len() - tail]).for_each(add);
        return;
    }
    let mut inner = Vec::new();
    for (a, b) in old.iter().zip(new).filter(|(a, b)| a != b) {
        match (inside(a), inside(b)) {
            (Some(x), Some(y)) if a.wraps_like(b) => inner.push((x, y, b.clip.and(clip))),
            _ => [a, b].into_iter().for_each(&mut add),
        }
    }
    inner.into_iter().for_each(|(x, y, clip)| changed(x, y, &clip, out));
}

/// How many commands may come or go in one place before the commands around it stop being recognised.
const AHEAD: usize = 40;

/// Places that differ although the old picture has been moved by `by`, within `kept`, the part of the screen it still covers.
/// A command that stands in both lists in the same order and paints the same there has its pixels ready. What doesn't move
/// with the page, such as a fixed header, differs by itself, and is painted anew both where it is and where it was carried to.
pub fn scrolled(old: &mut [Op], new: &[Op], by: (f32, f32), kept: &Rect) -> Vec<Rect> {
    let seen = |o: &Op| o.bounds.and(&o.clip).and(kept);
    let old: Vec<(&Op, bool)> = old.iter_mut().map(|o| (o.shift(by), &*o)).map(|(ok, o)| (o, ok)).filter(|(o, _)| !seen(o).is_empty()).collect();
    let new: Vec<&Op> = new.iter().filter(|o| !seen(o).is_empty()).collect();
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < old.len() || j < new.len() {
        let same = |i: usize, j: usize| old.get(i).zip(new.get(j)).is_some_and(|(a, b)| a.1 && a.0.paints_like(b, kept));
        if same(i, j) {
            (i, j) = (i + 1, j + 1);
            continue;
        }
        let step = (1..AHEAD).flat_map(|n| (0..=n).map(move |a| (a, n - a))).find(|&(a, b)| same(i + a, j + b)).unwrap_or((1, 1));
        let to = ((i + step.0).min(old.len()), (j + step.1).min(new.len()));
        out.extend(old[i..to.0].iter().map(|o| o.0).chain(new[j..to.1].iter().copied()).map(|o| pixels(&seen(o))));
        (i, j) = to;
    }
    out
}

/// Polecenia grupy, która leży na ekranie bez obrotu.
fn inside(op: &Op) -> Option<&[Op]> {
    match &op.kind {
        OpKind::Layer { content: Content::Ops(ops), inverse: None, .. } => Some(ops),
        _ => None,
    }
}

/// Makes the rectangles disjoint. Two that overlap become one when that adds little; otherwise only the rest of the second one stays,
/// so a sticky column and a strip that has just come into view don't turn into the whole window.
/// When there are too many, each next one goes to the one it wastes the least area with.
fn merge(list: &mut Vec<Rect>) {
    let mut out: Vec<Rect> = Vec::new();
    let mut left = std::mem::take(list);
    left.reverse();
    // Cutting makes more rectangles, so it has a limit. Joining only makes fewer, which is why this always ends.
    let mut cuts = 0;
    while let Some(r) = left.pop() {
        let waste = |o: &Rect| area(&o.or(&r)) - area(o);
        let nearest = || (0..out.len()).filter(|_| out.len() >= MANY).min_by(|&a, &b| waste(&out[a]).total_cmp(&waste(&out[b])));
        let Some(i) = out.iter().position(|o| !o.and(&r).is_empty()).or_else(nearest) else {
            out.push(r);
            continue;
        };
        let o = out[i];
        let common = o.and(&r);
        if out.len() >= MANY || cuts == MANY || area(&o.or(&r)) <= (area(&o) + area(&r) - area(&common)) * 1.25 {
            left.push(r.or(&out.swap_remove(i)));
        } else {
            cuts += 1;
            let sides = [Rect { y1: common.y0, ..r }, Rect { y0: common.y1, ..r }, Rect { x1: common.x0, y0: common.y0, y1: common.y1, ..r }, Rect { x0: common.x1, y0: common.y0, y1: common.y1, ..r }];
            left.extend(sides.into_iter().filter(|s| !s.is_empty()));
        }
    }
    *list = out;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joining_places() {
        let r = Rect::new;
        let mut list = vec![r(0.0, 0.0, 10.0, 10.0), r(20.0, 0.0, 10.0, 10.0), r(5.0, 5.0, 17.0, 2.0)];
        merge(&mut list);
        assert_eq!(list, [r(0.0, 0.0, 10.0, 10.0), r(20.0, 0.0, 10.0, 10.0), r(10.0, 5.0, 10.0, 2.0)]);
        let mut list = vec![r(0.0, 0.0, 10.0, 10.0), r(5.0, 0.0, 10.0, 9.0)];
        merge(&mut list);
        assert_eq!(list, [r(0.0, 0.0, 15.0, 10.0)]);
        // Two distant columns of many rows stay two groups of places, with nothing between them.
        let mut list: Vec<Rect> = (0..60).map(|i| r((i % 2) as f32 * 900.0, (i / 2) as f32 * 20.0, 10.0, 10.0)).collect();
        let all = list.clone();
        merge(&mut list);
        assert!(list.len() <= MANY && list.iter().all(|l| l.w() == 10.0), "{list:?}");
        assert!(all.iter().all(|a| list.iter().any(|l| l.or(a) == *l)));
        // A column and a strip under it stay a column and a strip.
        let mut list = vec![r(0.0, 0.0, 200.0, 800.0), r(0.0, 700.0, 1280.0, 100.0)];
        merge(&mut list);
        assert_eq!(list, [r(0.0, 0.0, 200.0, 800.0), r(200.0, 700.0, 1080.0, 100.0)]);
    }
}
