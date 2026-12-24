//! Co się zmieniło między klatkami. Polecenia obu klatek porównujemy wprost i odmalowujemy tylko miejsca, w których się różnią.

use crate::{
    list::List,
    raster::{Content, Mark, Op, OpKind, Seen, View},
    shape::Rect,
};
use rf_layout::Id;
use std::ops::Range;

/// Prostokąt w pikselach obrazu: lewa krawędź, góra, szerokość i wysokość.
pub type Patch = [usize; 4];

/// Od tylu osobnych miejsc taniej odmalować jedno wspólne.
const MANY: usize = 8;

/// Poprzednia klatka: z niej wiadomo, czego nie trzeba malować od nowa.
pub struct Last {
    pub ops: Vec<Op>,
    /// Grupy z wierzchu listy: ich elementy i polecenia, które z nich powstały.
    pub groups: Vec<(Range<usize>, Range<usize>)>,
    pub seen: Vec<Seen>,
    pub background: u32,
    /// Wydanie pamięci glifów, bo polecenia wskazują glify numerami.
    pub glyphs: u64,
    pub key: Option<Key>,
    pub stamp: u64,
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
        for op in new.iter().filter(|o| matches!(o.kind, OpKind::Backdrop { .. })) {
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

/// Polecenia grupy, która leży na ekranie bez obrotu.
fn inside(op: &Op) -> Option<&[Op]> {
    match &op.kind {
        OpKind::Layer { content: Content::Ops(ops), inverse: None, .. } => Some(ops),
        _ => None,
    }
}

/// Łączy prostokąty, które na siebie zachodzą, a gdy jest ich dużo, wszystkie naraz.
fn merge(list: &mut Vec<Rect>) {
    let mut out: Vec<Rect> = Vec::new();
    for mut r in list.drain(..) {
        while let Some(i) = out.iter().position(|o| !o.and(&r).is_empty()) {
            r = r.or(&out.swap_remove(i));
        }
        out.push(r);
        if out.len() > MANY {
            let all = out.drain(..).reduce(|a, b| a.or(&b)).unwrap();
            out.push(all);
        }
    }
    *list = out;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn laczenie_miejsc() {
        let r = Rect::new;
        let mut list = vec![r(0.0, 0.0, 10.0, 10.0), r(20.0, 0.0, 10.0, 10.0), r(5.0, 5.0, 17.0, 2.0)];
        merge(&mut list);
        assert_eq!(list, [r(0.0, 0.0, 30.0, 10.0)]);
        let mut list: Vec<Rect> = (0..20).map(|i| r(i as f32 * 20.0, 0.0, 10.0, 10.0)).collect();
        merge(&mut list);
        assert!(list.len() <= MANY && list.iter().any(|l| l.x0 == 0.0) && list.iter().any(|l| l.x1 == 390.0));
    }
}
