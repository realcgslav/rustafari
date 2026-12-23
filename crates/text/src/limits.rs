//! Ochrona przed fontami, które są poprawne, ale celowo tak splątane, że ich użycie trwałoby godzinami.
//!
//! Kilkaset bajtów, które wskazują na siebie nawzajem, może oznaczać miliardy kroków. Dlatego liczymy
//! koszt z góry, każdą część tylko raz.

/// Największy koszt przygotowania jednego języka w `GSUB` albo `GPOS`, w odwiedzonych glifach.
/// Najwięcej z 70 zmierzonych fontów potrzebuje Adwaita Sans: 10 426.
const MAX_LAYOUT: usize = 4 << 20;
/// Największa liczba składników jednego glifu, licząc zagnieżdżone.
const MAX_PARTS: usize = 4096;

/// Koszt odwołania poza listę. Biblioteka czytałaby wtedy przypadkowe bajty.
const BROKEN: usize = MAX_LAYOUT + 1;

struct Table<'a>(&'a [u8]);

impl Table<'_> {
    fn u16(&self, at: usize) -> Option<usize> {
        Some(u16::from_be_bytes(self.0.get(at..)?.first_chunk().copied()?) as usize)
    }

    fn u32(&self, at: usize) -> Option<usize> {
        Some(u32::from_be_bytes(self.0.get(at..)?.first_chunk().copied()?) as usize)
    }

    fn coverage(&self, at: usize) -> Option<usize> {
        let n = self.u16(at + 2)?;
        if self.u16(at)? == 1 {
            return Some(n);
        }
        let mut sum = 0;
        for r in (0..n).map(|i| at + 4 + i * 6) {
            let (Some(first), Some(last)) = (self.u16(r), self.u16(r + 2)) else { break };
            sum += 1 + (last + 1).saturating_sub(first);
            if sum > MAX_LAYOUT {
                break;
            }
        }
        Some(sum)
    }

    /// Uszkodzone części biblioteka pomija, więc kosztują tyle, ile dało się przeczytać.
    fn lookup(&self, at: usize, positions: bool) -> Option<usize> {
        // Rodzaje dopasowań kontekstowych i rozszerzeń mają w GPOS numery większe o dwa.
        let shift = if positions { 2 } else { 0 };
        let kind = self.u16(at)?;
        let mut sum = 1;
        for i in 0..self.u16(at + 4)? {
            sum += 1 + self.subtable(at + self.u16(at + 6 + i * 2).unwrap_or(usize::MAX / 2), kind, shift).unwrap_or(0);
            if sum > MAX_LAYOUT {
                break;
            }
        }
        Some(sum)
    }

    fn subtable(&self, mut at: usize, mut kind: usize, shift: usize) -> Option<usize> {
        if kind == 7 + shift {
            kind = self.u16(at + 2)?;
            at += self.u32(at + 4)?;
        }
        let field = match (kind.wrapping_sub(shift), self.u16(at)?) {
            (5, 3) => 6,
            (6, 3) => 6 + 2 * self.u16(at + 2)?,
            _ => 2,
        };
        self.coverage(at + self.u16(at + field)?)
    }

    fn feature(&self, at: usize, lookups: &[usize]) -> usize {
        let n = self.u16(at + 2).unwrap_or(0);
        (0..n).map_while(|i| self.u16(at + 4 + i * 2)).map(|l| 1 + lookups.get(l).copied().unwrap_or(BROKEN)).fold(0, usize::saturating_add)
    }

    fn language(&self, at: usize, features: &[usize]) -> usize {
        let n = self.u16(at + 4).unwrap_or(0);
        (0..n).map_while(|i| self.u16(at + 6 + i * 2)).map(|f| 1 + features.get(f).copied().unwrap_or(BROKEN)).fold(0, usize::saturating_add)
    }
}

/// Czy tabela `GSUB` albo `GPOS` jest dość prosta, żeby jej użyć. `data` sięga do końca fontu,
/// bo biblioteka nie pilnuje końca tabeli.
pub fn layout(data: &[u8], positions: bool) -> bool {
    let t = Table(data);
    let check = || {
        let (scripts, features, lookups) = (t.u16(4)?, t.u16(6)?, t.u16(8)?);
        let mut work = 0usize;
        let mut spend = |cost: usize| {
            work = work.saturating_add(cost);
            // Samo sprawdzanie też nie może trwać bez końca.
            (work <= 16 * MAX_LAYOUT).then_some(cost)
        };
        let lookups: Vec<usize> = (0..t.u16(lookups)?)
            .map(|i| spend(t.u16(lookups + 2 + i * 2).and_then(|at| t.lookup(lookups + at, positions)).unwrap_or(1)))
            .collect::<Option<_>>()?;
        let mut features: Vec<usize> = (0..t.u16(features)?)
            .map(|i| {
                let at = features + t.u16(features + 6 + i * 6)?;
                spend(t.u16(at + 2).unwrap_or(0))?;
                Some(t.feature(at, &lookups))
            })
            .collect::<Option<_>>()?;
        // Fonty zmienne podmieniają cechy zależnie od grubości. Liczy się najdroższa odmiana.
        if t.u16(2)? >= 1 && let Some(at) = t.u32(10).filter(|&at| at != 0) {
            for i in 0..t.u32(at + 4)? {
                spend(1)?;
                let Some(sub) = t.u32(at + 12 + i * 8).map(|s| at + s) else { break };
                for k in 0..t.u16(sub + 4).unwrap_or(0) {
                    let (Some(f), Some(alt)) = (t.u16(sub + 6 + k * 6), t.u32(sub + 8 + k * 6)) else { break };
                    spend(1 + t.u16(sub + alt + 2).unwrap_or(0))?;
                    if let Some(f) = features.get_mut(f) {
                        *f = t.feature(sub + alt, &lookups).max(*f);
                    }
                }
            }
        }
        for i in 0..t.u16(scripts)? {
            let script = scripts + t.u16(scripts + 6 + i * 6)?;
            let own = (0..t.u16(script + 2)?).map(|k| t.u16(script + 8 + k * 6));
            for lang in [t.u16(script).filter(|&d| d != 0)].into_iter().chain(own).flatten() {
                spend(1 + t.u16(script + lang + 4).unwrap_or(0))?;
                if t.language(script + lang, &features) > MAX_LAYOUT {
                    return None;
                }
            }
        }
        Some(())
    };
    check().is_some()
}

/// Czy glify złożone nie rozwijają się bez końca. `loca` musi mieć długie wpisy, gdy `wide`.
pub fn composites(glyf: &[u8], loca: &[u8], wide: bool) -> bool {
    let (glyf, loca) = (Table(glyf), Table(loca));
    let count = loca.0.len() / if wide { 4 } else { 2 };
    // Zero to glif jeszcze nieodwiedzony.
    let mut costs = vec![0usize; count];
    (0..count).all(|g| parts(&glyf, &loca, wide, g, 0, &mut costs) <= MAX_PARTS)
}

fn parts(glyf: &Table, loca: &Table, wide: bool, glyph: usize, depth: usize, costs: &mut [usize]) -> usize {
    match costs.get(glyph) {
        Some(0) if depth <= 32 => {}
        Some(0) => return MAX_PARTS + 1,
        Some(&c) => return c,
        None => return 1,
    }
    let at = if wide { loca.u32(glyph * 4) } else { loca.u16(glyph * 2).map(|v| v * 2) };
    let mut cost = 1usize;
    if let Some(at) = at
        && glyf.u16(at).is_some_and(|n| n >= 0x8000)
    {
        let mut at = at + 10;
        while let (Some(flags), Some(child)) = (glyf.u16(at), glyf.u16(at + 2)) {
            cost = cost.saturating_add(parts(glyf, loca, wide, child, depth + 1, costs));
            at += 6 + if flags & 1 != 0 { 2 } else { 0 } + if flags & 0x08 != 0 { 2 } else if flags & 0x40 != 0 { 4 } else if flags & 0x80 != 0 { 8 } else { 0 };
            if flags & 0x20 == 0 || cost > MAX_PARTS {
                break;
            }
        }
    }
    costs[glyph] = cost;
    cost
}
