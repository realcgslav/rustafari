//! Dokładne unieważnianie `:has()`. Zmiana w drzewie może przez `:has()` zmienić elementy daleko od siebie, ale zwykle
//! niczego nie zmienia. Zapamiętujemy więc wynik każdego `:has()` na elementach, które mogły go odczuć, i po zmianie
//! przeliczamy style tylko tam, gdzie wynik jest inny.

use crate::selector::{Comb, Reach, Selector, Simple, State};
use rf_dom::{Document, FastMap, NodeId};
use std::collections::HashSet;

/// Jedno `:has()` z arkusza.
struct Watch {
    has: Simple,
    /// The number of the first watch with the same `:has()`.
    kind: u32,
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
    kinds: FastMap<String, u32>,
    seen: FastMap<(u32, NodeId), bool>,
}

/// More elements than this that fit the inside of a `:has()` aren't worth remembering.
const FEW: usize = 16;

/// The elements inside `top` that could make this `:has()` true for `top` or for anything in it, unless there are many.
fn few(doc: &Document, state: &State, has: &Simple, top: NodeId) -> Option<Vec<NodeId>> {
    let Simple::Has(l) = has else { return None };
    let fit = doc.descendants(top).filter(|&n| doc.element_name(n).is_some() && l.iter().any(|(_, s)| s.matches(doc, n, state)));
    let some: Vec<NodeId> = fit.take(FEW + 1).collect();
    (some.len() <= FEW).then_some(some)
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
                    Simple::Has(_) => {
                        let next = self.list.len() as u32;
                        let kind = *self.kinds.entry(format!("{s:?}")).or_insert(next);
                        self.list.push(Watch { kind, has: s.clone(), fits: fits.clone(), reach, around: around(s), dynamic: s.is_dynamic() });
                    }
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
        let mut found: FastMap<(u32, NodeId), Option<Vec<NodeId>>> = FastMap::default();
        for (i, w) in self.list.iter().enumerate() {
            let rest = wide.iter().filter(|_| w.around);
            let mut asked: HashSet<NodeId> = HashSet::new();
            for &n in up.iter().chain(rest).filter(|&&n| doc.element_name(n).is_some()) {
                if w.fits.iter().all(|s| s.matches(doc, n, state)) {
                    asked.insert(n);
                } else {
                    self.seen.remove(&(i as u32, n));
                }
            }
            // A `:has()` with no other condition asks every ancestor, and each would search everything inside it again.
            // One search from the topmost of them answers for all.
            let top = |n: NodeId| if w.around { n } else { doc.ancestors(n).filter(|a| asked.contains(a)).last().unwrap_or(n) };
            let tops: FastMap<NodeId, NodeId> = asked.iter().map(|&n| (n, top(n))).collect();
            let shared: HashSet<NodeId> = tops.iter().filter(|(n, t)| n != t).map(|(_, t)| *t).collect();
            for (&n, t) in &tops {
                let few = if shared.contains(t) { found.entry((w.kind, *t)).or_insert_with(|| few(doc, state, &w.has, *t)).as_deref() } else { None };
                let now = few.is_none_or(|f| f.iter().any(|&m| doc.ancestors(m).any(|a| a == n))) && w.has.matches(doc, n, state);
                if self.seen.insert((i as u32, n), now) != Some(now) {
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
        // A chain of elements that all ask: one search has to give each its own answer.
        let mut d = rf_html::parse("<div id=a><div id=b><i class=y><b id=c></b></i></div><div id=e><u id=f></u></div></div>");
        let mut chain = Anchors::default();
        [":has(.y > *)", "div :has(.y > *)", "* :has(> u)"].iter().for_each(|s| drop(chain.note(&parse_list(s, None).unwrap()[0])));
        assert_eq!(chain.list.iter().map(|w| w.kind).collect::<Vec<_>>(), [0, 0, 2]);
        let mut holds = |d: &mut Document, kind: u32| {
            let up: HashSet<NodeId> = d.descendants(NodeId::ROOT).collect();
            chain.changed(d, &State::default(), &up);
            ["a", "b", "c", "e", "f"].into_iter().filter(|i| chain.seen[&(kind, d.by_id(i).unwrap())]).collect::<String>()
        };
        assert_eq!((holds(&mut d, 0), holds(&mut d, 1), holds(&mut d, 2)), ("ab".into(), "ab".into(), "e".into()));
        let [c, f] = ["c", "f"].map(|i| d.by_id(i).unwrap());
        let [i, e] = [c, f].map(|n| d.parent(n).unwrap());
        d.set_attr(i, "class", "");
        d.set_attr(e, "class", "y");
        assert_eq!((holds(&mut d, 0), holds(&mut d, 1)), ("a".into(), "a".into()));
        // More fitting elements than are worth remembering.
        for _ in 0..FEW + 5 {
            let n = d.create_element("i");
            d.append(f, n);
        }
        d.set_attr(f, "class", "y");
        assert_eq!((holds(&mut d, 0), holds(&mut d, 1)), ("ae".into(), "ae".into()));
        let mut blunt = Anchors::default();
        blunt.note(&parse_list(":host(:has(.b)) p", None).unwrap()[0]);
        assert!(blunt.blunt);
    }
}
