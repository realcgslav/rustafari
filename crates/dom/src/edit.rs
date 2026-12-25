//! Zmiany, które robią skrypty: podmiana tekstu, treść `<template>`, zwalnianie węzłów i zagęszczanie buforów.
//!
//! Strona bez skryptów nie używa niczego z tego pliku poza treścią `<template>`.

use crate::{Attr, Document, FastMap, Name, NodeData, NodeId, Ns, Span};
use std::rc::Rc;

/// Cechy elementów z `createElementNS`, których nie da się odczytać z samej nazwy.
#[derive(Clone, Default)]
pub(crate) struct Extra {
    ns: Option<Rc<str>>,
    /// Długość przedrostka nazwy, bez dwukropka.
    prefix: Option<u32>,
    /// Przestrzenie nazw atrybutów z `setAttributeNS`.
    attrs: Vec<(Name, Option<Rc<str>>, Option<u32>)>,
}

/// Tyle zmarnowanych bajtów tekstu nie jest jeszcze warte kopiowania.
const SLACK: usize = 64 << 10;

impl Document {
    /// Fragment bez rodzica, np. `DocumentFragment` ze skryptu.
    pub fn create_fragment(&mut self) -> NodeId {
        self.create(NodeData::Fragment)
    }

    /// Dodatkowy dokument w tych samych tablicach, np. z `DOMParser`. Jego korzeń nie ma rodzica.
    pub fn create_document(&mut self) -> NodeId {
        self.create(NodeData::Document)
    }

    /// Element z dowolnej przestrzeni nazw. `prefix` to długość przedrostka w `name`.
    pub fn create_element_full(&mut self, ns: Ns, uri: Option<&str>, name: &str, prefix: Option<usize>) -> NodeId {
        let n = self.create_element_ns(ns, name);
        if ns == Ns::Other && uri.is_some() || prefix.is_some() {
            self.extra.insert(n, Extra { ns: uri.filter(|_| ns == Ns::Other).map(Rc::from), prefix: prefix.map(|p| p as u32), attrs: vec![] });
        }
        n
    }

    /// Adres przestrzeni nazw elementu.
    pub fn ns_uri(&self, n: NodeId) -> Option<&str> {
        Some(match self.ns(n)? {
            Ns::Html => "http://www.w3.org/1999/xhtml",
            Ns::Svg => "http://www.w3.org/2000/svg",
            Ns::MathMl => "http://www.w3.org/1998/Math/MathML",
            Ns::Other => return self.extra.get(&n)?.ns.as_deref(),
        })
    }

    /// Przedrostek i nazwa lokalna elementu.
    pub fn split_name(&self, n: NodeId) -> Option<(Option<&str>, &str)> {
        let tag = self.tag(n)?;
        Some(match self.extra.get(&n).and_then(|e| e.prefix) {
            Some(p) => (Some(&tag[..p as usize]), &tag[p as usize + 1..]),
            None => (None, tag),
        })
    }

    /// Ustawia atrybut z przestrzenią nazw. `name` to nazwa kwalifikowana.
    pub fn set_attr_ns(&mut self, n: NodeId, uri: Option<&str>, name: &str, prefix: Option<usize>, value: &str) {
        self.set_attr(n, name, value);
        if uri.is_some() {
            let key = self.names.intern(name);
            let e = self.extra.entry(n).or_default();
            e.attrs.retain(|a| a.0 != key);
            e.attrs.push((key, uri.map(Rc::from), prefix.map(|p| p as u32)));
        }
    }

    /// Przestrzeń nazw, przedrostek i nazwa lokalna atrybutu.
    pub fn attr_parts<'a>(&'a self, n: NodeId, name: Name) -> (Option<&'a str>, Option<&'a str>, &'a str) {
        let full = self.names.str(name);
        if let Some((_, uri, prefix)) = self.extra.get(&n).and_then(|e| e.attrs.iter().find(|a| a.0 == name)) {
            return match prefix {
                Some(p) => (uri.as_deref(), Some(&full[..*p as usize]), &full[*p as usize + 1..]),
                None => (uri.as_deref(), None, full),
            };
        }
        // Parser zna tylko te atrybuty obce i zapisuje je pod pełną nazwą.
        if self.ns(n) != Some(Ns::Html) {
            if let Some(l) = full.strip_prefix("xlink:") {
                return (Some("http://www.w3.org/1999/xlink"), Some("xlink"), l);
            }
            if let Some(l) = full.strip_prefix("xml:") {
                return (Some("http://www.w3.org/XML/1998/namespace"), Some("xml"), l);
            }
            if full == "xmlns" || full == "xmlns:xlink" {
                return (Some("http://www.w3.org/2000/xmlns/"), full.contains(':').then_some("xmlns"), full.strip_prefix("xmlns:").unwrap_or(full));
            }
        }
        (None, None, full)
    }

    /// Podmienia treść węzła tekstowego, komentarza lub instrukcji.
    pub fn set_text(&mut self, n: NodeId, s: &str) {
        self.wasted += self.text(n).map_or(0, str::len);
        self.tidy();
        let new = self.store(s);
        self.version += 1;
        if let NodeData::Text(old) | NodeData::Comment(old) | NodeData::Pi(old) | NodeData::Doctype(old) = &mut self.nodes[n.index()].data {
            *old = new;
        }
    }

    // --- Treść <template> ---

    /// Treść szablonu: osobny fragment, którego nie widać z dokumentu.
    pub fn contents(&self, template: NodeId) -> Option<NodeId> {
        self.templates.get(&template).copied().filter(|&n| self.data(n) == NodeData::Fragment)
    }

    /// Szablon, do którego należy fragment.
    pub fn template_of(&self, contents: NodeId) -> Option<NodeId> {
        self.templates.get(&contents).copied().filter(|&n| self.data(n) != NodeData::Fragment)
    }

    /// Przenosi poddrzewo z innego dokumentu razem z cieniami, szablonami i stanem pól. Oddaje pary: numer tam i tutaj.
    /// W tamtym dokumencie węzły zostają bez połączeń, a zwolni je jego sprzątanie.
    pub fn transplant(&mut self, from: &mut Document, root: NodeId) -> Vec<(NodeId, NodeId)> {
        let mut pairs = Vec::new();
        // Węzeł do przeniesienia i jego nowy rodzic.
        let mut todo = vec![(root, None)];
        while let Some((n, parent)) = todo.pop() {
            let new = match from.data(n) {
                NodeData::Element { ns, name, .. } => {
                    let new = self.create_element_ns(ns, from.names.str(name));
                    for (k, v) in from.attrs(n) {
                        self.set_attr(new, from.names.str(k), v);
                    }
                    if let Some(mut e) = from.extra.remove(&n) {
                        e.attrs.iter_mut().for_each(|a| a.0 = self.names.intern(from.names.str(a.0)));
                        self.extra.insert(new, e);
                    }
                    new
                }
                NodeData::Text(_) => self.create_text(from.text(n).unwrap_or_default()),
                NodeData::Comment(_) => self.create_comment(from.text(n).unwrap_or_default()),
                NodeData::Pi(_) => self.create_pi(from.text(n).unwrap_or_default()),
                NodeData::Doctype(_) => self.create_doctype(from.text(n).unwrap_or_default()),
                NodeData::Fragment | NodeData::Document => self.create_fragment(),
            };
            if let Some(l) = from.live.remove(&n) {
                self.live.insert(new, l);
            }
            for (theirs, ours) in [(&mut from.shadows, &mut self.shadows), (&mut from.templates, &mut self.templates)] {
                // Gospodarz idzie przed swoim cieniem, więc para powstaje, gdy przychodzi fragment.
                if let Some(host) = theirs.get(&n).and_then(|h| pairs.iter().rfind(|p: &&(NodeId, NodeId)| p.0 == *h)).map(|p| p.1) {
                    ours.insert(host, new);
                    ours.insert(new, host);
                }
            }
            if let Some(p) = parent {
                self.append(p, new);
            }
            pairs.push((n, new));
            todo.extend(std::iter::successors(from.last_child(n), |&c| from.prev(c)).map(|c| (c, Some(new))));
            todo.extend([from.shadow(n), from.contents(n)].into_iter().flatten().map(|f| (f, None)));
        }
        for (old, _) in &pairs {
            if let Some(other) = from.shadows.remove(old) {
                from.shadows.remove(&other);
            }
            if let Some(other) = from.templates.remove(old) {
                from.templates.remove(&other);
            }
            from.detach(*old);
        }
        pairs
    }

    /// Miejsce, do którego parser i `innerHTML` wstawiają dzieci: dla szablonu jego treść, dla reszty sam węzeł.
    pub fn inside(&mut self, n: NodeId) -> NodeId {
        if !self.is_html(n, "template") {
            return n;
        }
        if let Some(c) = self.contents(n) {
            return c;
        }
        let c = self.create_fragment();
        self.templates.insert(n, c);
        self.templates.insert(c, n);
        c
    }

    // --- Szukanie po identyfikatorze ---

    /// Pierwszy element dokumentu z podanym `id`.
    ///
    /// Spis kandydatów powstaje przy pierwszym pytaniu i tylko rośnie, a każdy kandydat jest sprawdzany przy odczycie.
    /// Dzięki temu przenoszenie węzłów nic nie kosztuje.
    pub fn by_id(&mut self, id: &str) -> Option<NodeId> {
        self.first_with(Name::ID, id, |_, _| true)
    }

    /// Pierwszy element dokumentu o tej wartości `name`, który spełnia warunek.
    pub fn by_name(&mut self, name: &str, fits: impl Fn(&Document, NodeId) -> bool) -> Option<NodeId> {
        self.first_with(Name::NAME, name, fits)
    }

    fn first_with(&mut self, attr: Name, value: &str, fits: impl Fn(&Document, NodeId) -> bool) -> Option<NodeId> {
        if self.ids.is_none() {
            let mut ids: FastMap<Box<str>, Vec<NodeId>> = FastMap::default();
            for n in (0..self.nodes.len()).map(NodeId::from_index) {
                for v in [Name::ID, Name::NAME].into_iter().filter_map(|a| self.attr_named(n, a)) {
                    ids.entry(v.into()).or_default().push(n);
                }
            }
            self.ids = Some(ids);
        }
        let mut list = std::mem::take(self.ids.as_mut()?.get_mut(value)?);
        list.retain(|&n| [Name::ID, Name::NAME].into_iter().any(|a| self.attr_named(n, a) == Some(value)));
        list.sort_unstable_by_key(|n| n.index());
        list.dedup();
        let right = |n: NodeId| self.attr_named(n, attr) == Some(value) && fits(self, n);
        let mut live = list.iter().copied().filter(|&n| right(n) && self.root(n) == NodeId::ROOT);
        let first = live.next();
        let many = live.next().is_some();
        // Powtórzoną wartość rozstrzyga kolejność w dokumencie.
        let out = if many { self.descendants(NodeId::ROOT).find(|&n| right(n)) } else { first };
        self.ids.as_mut()?.insert(value.into(), list);
        out
    }

    pub(crate) fn note_id(&mut self, n: NodeId, id: &str) {
        if let Some(ids) = &mut self.ids {
            ids.entry(id.into()).or_default().push(n);
        }
    }

    /// Najwyższy przodek w tym samym drzewie. Cień i treść szablonu to osobne drzewa.
    pub fn root(&self, n: NodeId) -> NodeId {
        self.ancestors(n).last().unwrap_or(n)
    }

    /// Czy węzeł leży w dokumencie strony, także wewnątrz cienia.
    pub fn is_connected(&self, n: NodeId) -> bool {
        let mut root = self.root(n);
        while let Some(h) = self.host(root) {
            root = self.root(h);
        }
        root == NodeId::ROOT
    }

    /// Czy `a` jest węzłem `n` albo jego przodkiem.
    pub fn contains(&self, a: NodeId, n: NodeId) -> bool {
        std::iter::successors(Some(n), |&n| self.parent(n)).any(|p| p == a)
    }

    // --- Pamięć ---

    /// Zwalnia węzły, do których nie prowadzi ani dokument, ani żaden z `pins`. Drzewo żyje w całości albo wcale,
    /// a razem z nim jego cienie i treści szablonów.
    pub fn sweep(&mut self, pins: impl Iterator<Item = NodeId>) -> usize {
        let mut live = vec![0u64; self.nodes.len().div_ceil(64)];
        let mut todo = vec![NodeId::ROOT];
        todo.extend(pins);
        while let Some(n) = todo.pop() {
            if live[n.index() / 64] & 1 << (n.index() % 64) != 0 {
                continue;
            }
            let root = self.root(n);
            for n in std::iter::once(root).chain(self.descendants(root)) {
                live[n.index() / 64] |= 1 << (n.index() % 64);
                if let NodeData::Element { .. } | NodeData::Fragment = self.data(n) {
                    todo.extend(self.shadows.get(&n).into_iter().chain(self.templates.get(&n)));
                }
            }
        }
        let is_live = |n: &NodeId| live[n.index() / 64] & 1 << (n.index() % 64) != 0;
        self.free.iter().for_each(|n| debug_assert!(!is_live(n)));
        let known = self.vacant();
        let dead: Vec<NodeId> = (0..self.nodes.len()).map(NodeId::from_index).filter(|n| !is_live(n) && !known.contains(n)).collect();
        for &n in &dead {
            self.wasted += self.text(n).map_or(0, str::len) + self.attrs(n).map(|a| a.1.len()).sum::<usize>();
            if let NodeData::Element { attr_count, .. } = self.data(n) {
                self.lost += attr_count as usize;
            }
            self.nodes[n.index()] = crate::Node { parent: None, first_child: None, last_child: None, prev: None, next: None, data: NodeData::Fragment };
        }
        self.live.retain(|n, _| is_live(n));
        self.shadows.retain(|n, _| is_live(n));
        self.templates.retain(|n, _| is_live(n));
        self.extra.retain(|n, _| is_live(n));
        for list in self.ids.iter_mut().flat_map(|i| i.values_mut()) {
            list.retain(is_live);
        }
        self.ids.iter_mut().for_each(|i| i.retain(|_, list| !list.is_empty()));
        // Najniższe numery idą do użycia pierwsze, więc żywe węzły zbierają się na początku.
        self.free.extend(&dead);
        self.free.sort_unstable_by_key(|n| std::cmp::Reverse(n.index()));
        let len = self.nodes.len();
        let tail = self.free.iter().enumerate().take_while(|(i, n)| n.index() + i + 1 == len).count();
        self.free.drain(..tail);
        self.nodes.truncate(len - tail);
        if self.nodes.capacity() > 2 * self.nodes.len() + 1024 {
            self.nodes.shrink_to(self.nodes.len() * 3 / 2);
        }
        self.tidy();
        dead.len()
    }

    /// Liczba miejsc na węzły, żywych i wolnych.
    pub fn slots_used(&self) -> usize {
        self.nodes.len() - self.free.len()
    }

    /// Wolne miejsca, które dostaną następne węzły.
    fn vacant(&self) -> std::collections::HashSet<NodeId> {
        self.free.iter().copied().collect()
    }

    /// Sprawdza, które węzły zostały po [`Document::sweep`]. Numery z końca mogły zniknąć razem ze swoimi miejscami.
    pub fn alive(&self) -> impl Fn(&NodeId) -> bool + use<> {
        let (free, len) = (self.vacant(), self.nodes.len());
        move |n| n.index() < len && !free.contains(n)
    }

    /// Przepisuje bufor tekstu i atrybuty bez dziur, gdy zmarnowane miejsce przekroczyło połowę.
    pub fn tidy(&mut self) {
        if self.wasted > SLACK && self.wasted > self.text.len() / 2 {
            let old = std::mem::take(&mut self.text);
            let mut text = String::with_capacity(old.len().saturating_sub(self.wasted) + 1024);
            // Kopie węzłów dzielą tekst i mają go dzielić dalej.
            let mut moved: FastMap<(u32, u32), u32> = FastMap::default();
            let mut fix = |s: &mut Span| {
                if s.len == 0 {
                    s.start = 0;
                    return;
                }
                s.start = *moved.entry((s.start, s.len)).or_insert_with(|| {
                    let at = text.len() as u32;
                    text.push_str(&old[s.start as usize..(s.start + s.len) as usize]);
                    at
                });
            };
            for i in 0..self.nodes.len() {
                match &mut self.nodes[i].data {
                    NodeData::Text(s) | NodeData::Comment(s) | NodeData::Pi(s) | NodeData::Doctype(s) => fix(s),
                    NodeData::Element { attrs, attr_count, .. } => self.attrs[*attrs as usize..][..*attr_count as usize].iter_mut().for_each(|a| fix(&mut a.value)),
                    _ => {}
                }
            }
            self.text = text;
            self.wasted = 0;
        }
        if self.lost > SLACK / size_of::<Attr>() && self.lost > self.attrs.len() / 2 {
            let old = std::mem::take(&mut self.attrs);
            for n in &mut self.nodes {
                if let NodeData::Element { attrs, attr_count, .. } = &mut n.data {
                    let own = &old[*attrs as usize..][..*attr_count as usize];
                    *attrs = self.attrs.len() as u32;
                    self.attrs.extend_from_slice(own);
                }
            }
            self.lost = 0;
        }
    }

    /// Czy dokument urósł tak, że skrypt nie powinien już nic dodawać.
    pub fn is_full(&self) -> bool {
        self.nodes.len() > 20_000_000 || self.text.len() > 1 << 30 || self.attrs.len() > 60_000_000
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zwolnione_wezly_wracaja_do_uzycia() {
        let mut d = Document::new();
        let body = d.create_element("body");
        d.append(NodeId::ROOT, body);
        let keep = d.create_element("i");
        let inner = d.create_text("x");
        d.append(keep, inner);
        for _ in 0..1000 {
            let p = d.create_element("p");
            d.set_attr(p, "class", "jakaś klasa");
            let t = d.create_text("treść akapitu");
            d.append(p, t);
            d.append(body, p);
            d.detach(p);
        }
        assert_eq!(d.sweep([inner].into_iter()), 2000);
        assert_eq!(d.slots_used(), 4);
        assert_eq!((d.text(inner), d.parent(inner)), (Some("x"), Some(keep)));
        let (a, before) = (d.create_element("a"), d.heap_bytes());
        assert!(a.index() < 10 && before < 100_000, "{} {before}", a.index());
    }

    #[test]
    fn podmiana_tekstu_nie_puchnie() {
        let mut d = Document::new();
        let (a, b) = (d.create_text("stały tekst"), d.create_text(""));
        let copy = d.clone_shallow(a);
        for i in 0..100_000 {
            d.set_text(b, &format!("licznik {i}"));
        }
        assert_eq!((d.text(a), d.text(b), d.text(copy)), (Some("stały tekst"), Some("licznik 99999"), Some("stały tekst")));
        assert!(d.heap_bytes() < 400_000, "{}", d.heap_bytes());
    }

    /// The browser used to abort here: the freed element was the last in the document, and its place was gone.
    #[test]
    fn a_freed_element_is_not_looked_up() {
        let mut d = Document::new();
        assert_eq!(d.by_id("a"), None);
        let gone = d.create_element("p");
        d.set_attr(gone, "id", "a");
        assert_eq!((d.sweep(std::iter::empty()), d.by_id("a")), (1, None));
        let kept = d.create_element("p");
        d.set_attr(kept, "id", "a");
        d.append(NodeId::ROOT, kept);
        assert_eq!((d.sweep(std::iter::empty()), d.by_id("a")), (0, Some(kept)));
    }

    #[test]
    fn szablon_trzyma_tresc_osobno() {
        let mut d = Document::new();
        let t = d.create_element("template");
        d.append(NodeId::ROOT, t);
        let (c, p) = (d.inside(t), d.create_element("p"));
        d.append(c, p);
        assert_eq!((d.descendants(NodeId::ROOT).count(), d.contents(t), d.template_of(c)), (1, Some(c), Some(t)));
        assert_eq!(d.sweep(std::iter::empty()), 0);
        let copy = d.clone_deep(t);
        assert_eq!(d.children(d.contents(copy).unwrap()).count(), 1);
    }

    #[test]
    fn szukanie_po_id() {
        let mut d = Document::new();
        let [a, b] = ["a", "b"].map(|t| d.create_element(t));
        d.set_attr(a, "id", "x");
        assert_eq!(d.by_id("x"), None);
        d.append(NodeId::ROOT, a);
        assert_eq!(d.by_id("x"), Some(a));
        d.set_attr(b, "id", "x");
        d.insert_before(NodeId::ROOT, b, Some(a));
        assert_eq!(d.by_id("x"), Some(b));
        d.set_attr(b, "id", "y");
        assert_eq!((d.by_id("x"), d.by_id("y")), (Some(a), Some(b)));
    }

    #[test]
    fn przenoszenie_miedzy_dokumentami() {
        let (mut a, mut b) = (Document::new(), Document::new());
        let host = a.create_element("div");
        a.append(NodeId::ROOT, host);
        a.set_attr_ns(host, Some("urn:x"), "x:y", Some(1), "1");
        let field = a.create_element("input");
        a.append(host, field);
        a.set_value(field, "wpisane".into());
        let root = a.attach_shadow(host);
        let inner = a.create_text("cień");
        a.append(root, inner);
        let template = a.create_element("template");
        a.append(host, template);
        let content = a.inside(template);
        let deep = a.create_element("p");
        a.append(content, deep);
        b.create_element("zajete-miejsce");
        let pairs = b.transplant(&mut a, host);
        let new = |n: NodeId| pairs.iter().find(|p| p.0 == n).unwrap().1;
        assert_eq!(pairs.len(), 7);
        assert_eq!(b.children(new(host)).collect::<Vec<_>>(), [new(field), new(template)]);
        assert_eq!((b.shadow(new(host)), b.host(new(root))), (Some(new(root)), Some(new(host))));
        assert_eq!((b.contents(new(template)), b.first_child(new(content))), (Some(new(content)), Some(new(deep))));
        assert_eq!((&*b.value(new(field)), b.text(new(inner))), ("wpisane", Some("cień")));
        let name = b.names.get("x:y").unwrap();
        assert_eq!(b.attr_parts(new(host), name), (Some("urn:x"), Some("x"), "y"));
        assert_eq!((a.first_child(NodeId::ROOT), a.shadow(host)), (None, None));
    }
}
