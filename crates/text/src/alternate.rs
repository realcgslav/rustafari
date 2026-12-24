//! Choosing one of several shapes of a letter, e.g. `'cv01' 2`.
//!
//! In OpenType the value 1 means the first shape. `swash` counts from zero, so 1 gives the second shape, and nothing
//! when there is only one. These substitutions are therefore made here, before the rest of shaping.

use crate::{Tag, Face};
use skrifa::{
    FontRef, GlyphId,
    raw::{
        TableProvider,
        tables::gsub::{AlternateSubst, Gsub, SubstitutionSubtables},
    },
};

/// A value no font has so many shapes for: `swash` then skips the choice, but still makes the feature's other changes.
const SKIP: u16 = u16::MAX;

fn table(face: &Face) -> Option<Gsub<'_>> {
    FontRef::from_index((*face.data).as_ref(), face.index as u32).ok()?.gsub().ok()
}

/// Features that choose a shape, and the numbers of the lookups that do it.
fn lookups(face: &Face) -> Option<Vec<(Tag, u16)>> {
    let gsub = table(face)?;
    let (features, all) = (gsub.feature_list().ok()?, gsub.lookup_list().ok()?);
    let chooses = |i: u16| all.lookups().get(i as usize).is_ok_and(|l| matches!(l.subtables(), Ok(SubstitutionSubtables::Alternate(_))));
    let mut out = Vec::new();
    for r in features.feature_records() {
        let Ok(f) = r.feature(features.offset_data()) else { continue };
        let tag = Tag::from_be_bytes(r.feature_tag().to_be_bytes());
        out.extend(f.lookup_list_indices().iter().map(|i| (tag, i.get())).filter(|i| chooses(i.1)));
    }
    // Every script and language has its own record of the same feature.
    out.sort_unstable();
    out.dedup();
    Some(out)
}

/// The shapes chosen for one piece of text: lookups in the order of the font and values from one.
pub struct Choice<'a> {
    gsub: Gsub<'a>,
    wanted: Vec<(u16, u16, Tag)>,
}

impl<'a> Choice<'a> {
    /// `None` when these features choose nothing in this font.
    pub fn new(face: &'a Face, features: impl Iterator<Item = (Tag, u16)> + Clone) -> Option<Choice<'a>> {
        let known = face.alternates.get_or_init(|| lookups(face).unwrap_or_default());
        let value = |tag: Tag| features.clone().filter(|f| f.0 == tag).last().map_or(0, |f| f.1);
        let mut wanted: Vec<_> = known.iter().map(|&(tag, i)| (i, value(tag), tag)).filter(|w| w.1 > 0).collect();
        wanted.sort_unstable();
        (!wanted.is_empty()).then(|| Some(Choice { gsub: table(face)?, wanted }))?
    }

    /// The same features for `swash`, which should leave the choice to us.
    pub fn done(&self) -> impl Iterator<Item = (Tag, u16)> {
        self.wanted.iter().map(|w| (w.2, SKIP))
    }

    pub fn glyph(&self, mut glyph: u16) -> u16 {
        for &(lookup, value, _) in &self.wanted {
            let Some(Ok(SubstitutionSubtables::Alternate(all))) = self.gsub.lookup_list().ok().and_then(|l| l.lookups().get(lookup as usize).ok()).map(|l| l.subtables()) else { continue };
            let found = all.iter().flatten().find_map(|s| {
                let AlternateSubst::Format1(s) = s else { return None };
                let set = s.alternate_sets().get(s.coverage().ok()?.get(GlyphId::from(glyph))? as usize).ok()?;
                Some(set.alternate_glyph_ids().get(value as usize - 1)?.get().to_u16())
            });
            glyph = found.unwrap_or(glyph);
        }
        glyph
    }
}
