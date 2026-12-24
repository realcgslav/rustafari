//! Dokładne unieważnianie `:has()`. Zmiana w drzewie może przez `:has()` zmienić elementy daleko od siebie, ale zwykle
//! niczego nie zmienia. Zapamiętujemy więc wynik każdego `:has()` na elementach, które mogły go odczuć, i po zmianie
//! przeliczamy style tylko tam, gdzie wynik jest inny.

use crate::selector::{Comb, Reach, Selector, Simple, State};
use rf_dom::{Document, FastMap, NodeId};
use std::collections::HashSet;

/// Jedno `:has()` z arkusza.
struct Watch {
    has: Simple,
    /// Pozostałe warunki na ten sam element. Gdy nie są spełnione, wynik `:has()` nic nie znaczy. Później element
    /// dopasuje dopiero zmiana jego własnej nazwy, a ona i tak przelicza jego style.
    fits: Vec<Simple>,
    /// Dokąd sięga zmiana wyniku, licząc od elementu z `:has()`.
    reach: Reach,
    /// Czy `:has(+ x)` albo `:has(~ x)` patrzy na rodzeństwo.
    around: bool,
    /// Czy wynik zmienia też wskazanie, fokus albo zaznaczenie.
    dynamic: bool,
}

#[derive(Default)]
pub(crate) struct Anchors {
    list: Vec<Watch>,
    /// Czy jakiegoś `:has()` nie umiemy śledzić, bo zagląda do cienia.
    blunt: bool,
    seen: FastMap<(u32, NodeId), bool>,
}

fn any(l: &[Selector], f: &dyn Fn(&Simple) -> bool) -> bool {
    l.iter().flat_map(|s| s.parts.iter()).flat_map(|p| &p.simples).any(f)
}

fn has(s: &Simple) -> bool {
    match s {
        Simple::Has(_) => true,
        Simple::Not(l) | Simple::Is(l) | Simple::Host { list: l, .. } | Simple::Nth { of: Some(l), .. } => any(l, &has),
        _ => false,
    }
}

fn around(s: &Simple) -> bool {
    match s {
        Simple::Has(l) => l.iter().any(|(c, s)| matches!(c, Comb::Next | Comb::Later) || any(std::slice::from_ref(s), &around)),
        Simple::Not(l) | Simple::Is(l) => any(l, &around),
        _ => false,
    }
}

impl Anchors {
    /// Returns the numbers of new watches.
    pub fn note(&mut self, sel: &Selector) -> std::ops::Range<u32> {
        let start = self.list.len() as u32;
        if any(std::slice::from_ref(sel), &has) {
            self.dig(sel, Reach::Descendants, &[]);
        }
        start..self.list.len() as u32
    }

    /// `outer` to warunki, które musi spełnić ten sam element, gdy selektor jest zagnieżdżony w innym.
    fn dig(&mut self, sel: &Selector, base: Reach, outer: &[Simple]) {
        for (i, part) in sel.parts.iter().enumerate().filter(|(_, p)| p.simples.iter().any(has)) {
            let reach = sel.parts[..i].iter().fold(base, |r, p| {
                r.max(match p.comb {
                    Comb::Slot | Comb::Host => Reach::Document,
                    Comb::Next | Comb::Later => Reach::Siblings,
                    _ => Reach::Descendants,
                })
            });
            let outer = if i == 0 { outer } else { &[] };
            let fits: Vec<Simple> = outer.iter().chain(part.simples.iter().filter(|s| !has(s))).cloned().collect();
            self.blunt |= part.simples.iter().any(|s| s.is_host(true));
            for s in part.simples.iter().filter(|s| has(s)) {
                match s {
                    Simple::Not(l) | Simple::Is(l) => l.iter().for_each(|s| self.dig(s, reach, &fits)),
                    Simple::Has(_) => self.list.push(Watch { has: s.clone(), fits: fits.clone(), reach, around: around(s), dynamic: s.is_dynamic() }),
                    _ => self.blunt = true,
                }
            }
        }
    }

    /// Keeps the results known to another cascade, if it watched the same selectors.
    pub fn succeed(&mut self, old: Anchors) {
        if self.list.len() == old.list.len() {
            self.seen = old.seen;
        }
    }

    pub fn watching(&self) -> bool {
        !self.seen.is_empty()
    }

    /// Zapomina węzły, których numery dostaną następne.
    pub fn retain(&mut self, alive: impl Fn(&NodeId) -> bool) {
        self.seen.retain(|(_, n), _| alive(n));
    }

    /// Zmienił się stan, na przykład wskazanie, więc wyniki zależne od niego są nieaktualne.
    pub fn touched(&mut self) {
        let list = &self.list;
        self.seen.retain(|(i, _), _| !list[*i as usize].dynamic);
    }

    /// Elementy, dla których wynik `:has()` jest inny niż poprzednio albo jeszcze nieznany, i zasięg tej zmiany.
    /// `up` to rodzice zmienionych węzłów i wszyscy ich przodkowie.
    /// The last value is the number of the watch.
    pub fn changed(&mut self, doc: &Document, state: &State, up: &HashSet<NodeId>) -> Vec<(NodeId, Reach, u32)> {
        if self.blunt {
            return vec![(NodeId::ROOT, Reach::Document, 0)];
        }
        let wide: Vec<NodeId> = if self.list.iter().any(|w| w.around) { up.iter().flat_map(|&n| doc.children(n)).filter(|n| !up.contains(n)).collect() } else { vec![] };
        let mut out = Vec::new();
        for (i, w) in self.list.iter().enumerate() {
            let rest = wide.iter().filter(|_| w.around);
            for &n in up.iter().chain(rest).filter(|&&n| doc.element_name(n).is_some()) {
                let key = (i as u32, n);
                if !w.fits.iter().all(|s| s.matches(doc, n, state)) {
                    self.seen.remove(&key);
                    continue;
                }
                let now = w.has.matches(doc, n, state);
                if self.seen.insert(key, now) != Some(now) {
                    out.push((n, w.reach, i as u32));
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::selector::parse_list;

    #[test]
    fn zmiana_wyniku() {
        let mut d = rf_html::parse("<div id=a class=k><p id=b></p><p id=c></p></div>");
        let sels: Vec<Selector> = [".k:has(.x)", "p:not(:has(+ .x))", ".q :is(.z:has(.x))"].iter().flat_map(|s| parse_list(s, None).unwrap()).collect();
        let mut an = Anchors::default();
        sels.iter().for_each(|s| drop(an.note(s)));
        assert!(!an.blunt);
        let [a, b, c] = ["a", "b", "c"].map(|i| d.by_id(i).unwrap());
        let up: HashSet<NodeId> = [a].into_iter().chain(d.ancestors(a)).collect();
        let mut step = |d: &Document| {
            let mut v: Vec<_> = an.changed(d, &State::default(), &up).into_iter().map(|c| (c.0, c.1)).collect();
            v.sort_by_key(|p| p.0.index());
            v
        };
        let own = Reach::Descendants;
        // Za pierwszym razem poprzedni wynik jest nieznany.
        assert_eq!(step(&d), [(a, own), (b, own), (c, own)]);
        assert_eq!(step(&d), []);
        d.set_attr(c, "class", "x");
        assert_eq!(step(&d), [(a, own), (b, own)]);
        d.set_attr(b, "class", "x");
        assert_eq!(step(&d), []);
        // Gdy element przestaje pasować, wynik się nie liczy, a po powrocie jest znów nieznany.
        d.set_attr(a, "class", "");
        d.set_attr(b, "class", "");
        d.set_attr(c, "class", "");
        assert_eq!(step(&d), [(b, own)]);
        d.set_attr(a, "class", "k");
        assert_eq!(step(&d), [(a, own)]);
        // Człon w głębi zagnieżdżonego selektora dotyczy przodka, więc zmiana sięga jego potomków.
        let mut deep = Anchors::default();
        deep.note(&parse_list(".q:is(.a:has(.b) + .c)", None).unwrap()[0]);
        assert!(!deep.blunt && deep.list[0].reach == Reach::Siblings && deep.list[0].fits.len() == 1);
        let mut blunt = Anchors::default();
        blunt.note(&parse_list(":host(:has(.b)) p", None).unwrap()[0]);
        assert!(blunt.blunt);
    }
}
