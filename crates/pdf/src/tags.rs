//! The order in which the author of a file wants a page read. Tagged files have a tree of headings, paragraphs and cells, and the
//! leaves of that tree are pieces of pages. Only the way up from the pieces of one page is looked at: the tree of a book is large.

use hayro_interpret::hayro_syntax::{
    Pdf,
    object::{Array, Dict, MaybeRef, Object, ObjectIdentifier},
    page::Page,
};
use std::collections::HashMap;

/// Limits for files made to keep a reader busy.
const DEEP: usize = 60;
const PIECES: usize = 20_000;
const KIDS: usize = 500_000;

/// The way from the root to a piece: which child it is at every step.
type Way = Vec<u32>;

/// The place of every piece of the page in the order of reading, by the number that the page gives it.
pub fn order(pdf: &Pdf, page: &Page<'_>) -> HashMap<i32, u32> {
    ways(pdf, page).map_or(HashMap::new(), |mut w| {
        w.sort();
        w.into_iter().enumerate().map(|(i, (_, piece))| (piece, i as u32)).collect()
    })
}

fn ways(pdf: &Pdf, page: &Page<'_>) -> Option<Vec<(Way, i32)>> {
    let tree = pdf.xref().get::<Dict<'_>>(pdf.xref().root_id())?.get::<Dict<'_>>("StructTreeRoot")?;
    let owners = numbered(tree.get::<Dict<'_>>("ParentTree")?, page.raw().get::<i32>("StructParents")?)?;
    // Which child of its parent an element is, for every parent met so far.
    let mut seen: HashMap<ObjectIdentifier, HashMap<ObjectIdentifier, u32>> = HashMap::new();
    let mut found: HashMap<ObjectIdentifier, Way> = HashMap::new();
    let (mut out, mut left) = (vec![], KIDS);
    for (piece, owner) in owners.raw_iter().enumerate().take(PIECES) {
        let MaybeRef::Ref(r) = owner else { continue };
        let id = ObjectIdentifier::from(r);
        let Some(element) = pdf.xref().get::<Dict<'_>>(id) else { continue };
        let mut way = match found.get(&id) {
            Some(w) => w.clone(),
            None => {
                let w = climb(&element, id, &mut seen, &mut left)?;
                found.insert(id, w.clone());
                w
            }
        };
        way.push(kids(&element).iter().position(|k| match k {
            MaybeRef::NotRef(Object::Number(n)) => n.as_i64() == piece as i64,
            MaybeRef::NotRef(Object::Dict(d)) => d.get::<i32>("MCID") == Some(piece as i32),
            _ => false,
        }).unwrap_or(0) as u32);
        out.push((way, piece as i32));
    }
    Some(out)
}

fn climb(element: &Dict<'_>, id: ObjectIdentifier, seen: &mut HashMap<ObjectIdentifier, HashMap<ObjectIdentifier, u32>>, left: &mut usize) -> Option<Way> {
    let (mut element, mut id, mut way) = (element.clone(), id, vec![]);
    for _ in 0..DEEP {
        let (Some(above), Some(parent)) = (element.get_ref("P"), element.get::<Dict<'_>>("P")) else { break };
        let above = ObjectIdentifier::from(above);
        let places = match seen.entry(above) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => {
                let all = kids(&parent);
                *left = left.checked_sub(all.len())?;
                e.insert(all.iter().enumerate().filter_map(|(i, k)| if let MaybeRef::Ref(r) = k { Some(((*r).into(), i as u32)) } else { None }).collect())
            }
        };
        way.push(*places.get(&id).unwrap_or(&0));
        (element, id) = (parent, above);
    }
    way.reverse();
    Some(way)
}

fn kids<'a>(d: &Dict<'a>) -> Vec<MaybeRef<Object<'a>>> {
    match d.get_raw::<Object<'_>>("K") {
        Some(MaybeRef::NotRef(Object::Array(a))) => a.raw_iter().take(KIDS).collect(),
        // One child, or an array of them behind a number.
        Some(k) => match d.get::<Array<'_>>("K") {
            Some(a) => a.raw_iter().take(KIDS).collect(),
            None => vec![k],
        },
        None => vec![],
    }
}

/// Looks a number up in a tree of numbers.
fn numbered<'a>(root: Dict<'a>, wanted: i32) -> Option<Array<'a>> {
    let mut left = vec![root];
    for _ in 0..PIECES {
        let node = left.pop()?;
        if let Some(all) = node.get::<Array<'_>>("Nums") {
            let mut all = all.iter::<Object<'_>>();
            while let (Some(key), Some(to)) = (all.next(), all.next()) {
                if matches!(&key, Object::Number(n) if n.as_i64() == wanted as i64) {
                    return if let Object::Array(a) = to { Some(a) } else { None };
                }
            }
        }
        let holds = |d: &Dict<'_>| {
            let ends: Option<Vec<i32>> = d.get::<Array<'_>>("Limits").map(|l| l.iter::<i32>().collect());
            ends.is_none_or(|e| e.len() != 2 || (e[0]..=e[1]).contains(&wanted))
        };
        if let Some(kids) = node.get::<Array<'_>>("Kids") {
            left.extend(kids.iter::<Dict<'_>>().filter(holds));
        }
    }
    None
}
