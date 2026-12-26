//! Shadow DOM: korzeń cienia, sloty i spłaszczone drzewo, które widać na ekranie.
//!
//! Strona bez komponentów ma pustą mapę cieni, więc każda z tych funkcji kończy się na jednym sprawdzeniu.

use crate::{Document, NodeData, NodeId};

impl Document {
    /// Dodaje elementowi pusty korzeń cienia.
    pub fn attach_shadow(&mut self, host: NodeId) -> NodeId {
        let root = self.create(NodeData::Fragment);
        self.shadows.insert(host, root);
        self.shadows.insert(root, host);
        root
    }

    pub fn has_shadows(&self) -> bool {
        !self.shadows.is_empty()
    }

    /// Korzeń cienia elementu.
    pub fn shadow(&self, host: NodeId) -> Option<NodeId> {
        self.shadows.get(&host).copied().filter(|&n| self.data(n) == NodeData::Fragment)
    }

    /// Element, do którego należy korzeń cienia.
    pub fn host(&self, root: NodeId) -> Option<NodeId> {
        self.shadows.get(&root).copied().filter(|&n| self.data(n) != NodeData::Fragment)
    }

    /// Korzeń drzewa, w którym leży węzeł: dokument albo korzeń cienia. Wyznacza zasięg stylów i identyfikatorów.
    pub fn scope(&self, n: NodeId) -> NodeId {
        if !self.has_shadows() {
            return NodeId::ROOT;
        }
        self.ancestors(n).last().unwrap_or(n)
    }

    /// Slot, w którym pokazuje się dziecko gospodarza cienia.
    pub fn assigned_slot(&self, n: NodeId) -> Option<NodeId> {
        let root = self.shadow(self.parent(n)?)?;
        matches!(self.data(n), NodeData::Element { .. } | NodeData::Text(_)).then_some(())?;
        let name = self.attr(n, "slot").unwrap_or_default();
        self.slots(root).find(|&s| self.slot_name(s) == name)
    }

    /// Treść wstawiona w slot. Pusta, gdy slot pokazuje własne dzieci albo nie jest slotem.
    pub fn assigned_nodes(&self, slot: NodeId) -> Vec<NodeId> {
        if !self.has_shadows() || !self.is_html(slot, "slot") {
            return Vec::new();
        }
        let root = self.scope(slot);
        let Some(host) = self.host(root) else { return Vec::new() };
        let name = self.slot_name(slot);
        // Z kilku slotów o tej samej nazwie działa tylko pierwszy.
        if self.slots(root).find(|&s| self.slot_name(s) == name) != Some(slot) {
            return Vec::new();
        }
        let fits = |&n: &NodeId| match self.data(n) {
            NodeData::Element { .. } => self.attr(n, "slot").unwrap_or_default() == name,
            NodeData::Text(_) => name.is_empty(),
            _ => false,
        };
        self.children(host).filter(fits).collect()
    }

    /// Czy slot pokazuje treść wstawioną z zewnątrz, także przez inne sloty.
    pub fn is_filled(&self, slot: NodeId) -> bool {
        self.assigned_nodes(slot).iter().any(|&n| !self.is_html(n, "slot") || self.flat_children(n).next().is_some())
    }

    fn slots(&self, root: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        self.descendants(root).filter(|&n| self.is_html(n, "slot"))
    }

    fn slot_name(&self, slot: NodeId) -> &str {
        self.attr(slot, "name").unwrap_or_default()
    }

    /// The `<summary>` that opens and closes a `<details>`.
    pub fn summary(&self, details: NodeId) -> Option<NodeId> {
        self.children(details).find(|&c| self.is_html(c, "summary"))
    }

    /// The `<details>` that shows `n` in its `::details-content`: all its children are there but the first `<summary>`.
    pub fn folder(&self, n: NodeId) -> Option<NodeId> {
        self.parent(n).filter(|&p| self.is_html(p, "details") && self.summary(p) != Some(n))
    }

    /// Whether `n` is in a closed `<details>`. The page can still show it with `content-visibility`.
    pub fn is_folded(&self, n: NodeId) -> bool {
        self.folder(n).is_some_and(|d| self.attr(d, "open").is_none())
    }

    /// Dzieci w spłaszczonym drzewie: gospodarz pokazuje swój cień, a slot treść, którą dostał.
    pub fn flat_children(&self, n: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let assigned = self.assigned_nodes(n);
        let own = if assigned.is_empty() { self.first_child(self.shadow(n).unwrap_or(n)) } else { None };
        assigned.into_iter().chain(std::iter::successors(own, |&c| self.next(c)))
    }

    /// Rodzic w spłaszczonym drzewie. `None` też dla dziecka gospodarza, które nie trafiło do żadnego slotu.
    pub fn flat_parent(&self, n: NodeId) -> Option<NodeId> {
        let parent = self.parent(n)?;
        if !self.has_shadows() {
            Some(parent)
        } else if self.shadow(parent).is_some() {
            self.assigned_slot(n)
        } else {
            self.host(parent).or(Some(parent))
        }
    }

    pub fn flat_ancestors(&self, n: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        std::iter::successors(self.flat_parent(n), |&p| self.flat_parent(p))
    }

    /// Potomkowie w kolejności dokumentu razem z zawartością cieni. Treść cienia idzie przed dziećmi gospodarza.
    pub fn all_descendants(&self, root: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let mut left = vec![];
        let push = |left: &mut Vec<NodeId>, n: NodeId| {
            left.extend(std::iter::successors(self.last_child(n), |&c| self.prev(c)));
            if let Some(s) = self.shadow(n) {
                left.extend(std::iter::successors(self.last_child(s), |&c| self.prev(c)));
            }
        };
        push(&mut left, root);
        std::iter::from_fn(move || {
            let n = left.pop()?;
            push(&mut left, n);
            Some(n)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splaszczone_drzewo() {
        let mut d = Document::new();
        let host = d.create_element("x-a");
        d.append(NodeId::ROOT, host);
        let (icon, text, stray) = (d.create_element("i"), d.create_text("tekst"), d.create_element("b"));
        d.set_attr(icon, "slot", "ikona");
        d.set_attr(stray, "slot", "brak");
        [icon, text, stray].map(|n| d.append(host, n));

        let root = d.attach_shadow(host);
        let [box_, named, second, main, empty, spare] = ["div", "slot", "slot", "slot", "slot", "u"].map(|t| d.create_element(t));
        d.set_attr(named, "name", "ikona");
        d.set_attr(second, "name", "ikona");
        d.set_attr(empty, "name", "pusty");
        d.append(root, box_);
        [named, second, main, empty].map(|n| d.append(box_, n));
        d.append(empty, spare);

        let flat = |n| d.flat_children(n).collect::<Vec<_>>();
        assert_eq!(flat(host), [box_]);
        assert_eq!((flat(named), flat(second), flat(main), flat(empty)), (vec![icon], vec![], vec![text], vec![spare]));
        assert_eq!((d.assigned_slot(icon), d.assigned_slot(stray)), (Some(named), None));
        assert_eq!(d.flat_ancestors(icon).collect::<Vec<_>>(), [named, box_, host, NodeId::ROOT]);
        assert_eq!((d.scope(spare), d.scope(icon)), (root, NodeId::ROOT));
        assert_eq!(d.all_descendants(NodeId::ROOT).count(), 10);
        assert_eq!(d.descendants(NodeId::ROOT).count(), 4);
    }
}
