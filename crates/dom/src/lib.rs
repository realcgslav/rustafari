//! DOM w zwartych tablicach.
//!
//! Węzeł ma 32 bajty, a tekst i wartości atrybutów leżą w jednym buforze dokumentu.
//! Zamknięcie strony zwalnia więc kilka dużych bloków zamiast tysięcy małych.

mod edit;
mod form;
mod shadow;

pub use form::{Control, Picked, Range};

use std::{
    collections::HashMap,
    hash::{BuildHasherDefault, Hasher},
    num::NonZeroU32,
    rc::Rc,
};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct NodeId(NonZeroU32);

impl NodeId {
    /// Korzeń dokumentu.
    pub const ROOT: NodeId = NodeId(NonZeroU32::MIN);

    pub fn index(self) -> usize {
        self.0.get() as usize - 1
    }

    /// Numer do przechowania poza Rustem, np. w obiekcie skryptu.
    pub fn raw(self) -> u32 {
        self.0.get()
    }

    pub fn from_raw(n: u32) -> Option<Self> {
        NonZeroU32::new(n).map(NodeId)
    }

    fn from_index(i: usize) -> Self {
        let n = u32::try_from(i + 1).expect("za dużo węzłów w dokumencie");
        NodeId(NonZeroU32::new(n).unwrap())
    }
}

/// Nazwa znacznika, atrybutu lub klasy zamieniona na liczbę.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Name(u32);

impl Name {
    // Atrybuty czytane przy każdym dopasowaniu selektora mają stałe numery, więc nie wymagają szukania w słowniku.
    pub const ID: Name = Name(0);
    pub const CLASS: Name = Name(1);
    pub const NAME: Name = Name(3);
    pub const STYLE: Name = Name(2);
}

/// Prosty, szybki hash (FxHash). Klucze są krótkie i żyją tylko w obrębie jednej strony.
#[derive(Default, Clone, Copy)]
pub struct FastHasher(u64);

impl Hasher for FastHasher {
    fn write(&mut self, bytes: &[u8]) {
        for c in bytes.chunks(8) {
            let mut b = [0; 8];
            b[..c.len()].copy_from_slice(c);
            self.write_u64(u64::from_le_bytes(b));
        }
    }
    fn write_u64(&mut self, v: u64) {
        self.0 = (self.0.rotate_left(5) ^ v).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
    fn write_u8(&mut self, v: u8) {
        self.write_u64(v as u64);
    }
    fn write_usize(&mut self, v: usize) {
        self.write_u64(v as u64);
    }
    fn finish(&self) -> u64 {
        // Tablica mieszająca używa najniższych i najwyższych bitów, więc mieszamy je na koniec.
        self.0 ^ (self.0 >> 32)
    }
}

/// Przy tylu zmarnowanych bajtach tekstu nie czekamy na koniec zadania.
const SPARE: usize = 16 << 20;

pub type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<FastHasher>>;

/// Słownik nazw jednego dokumentu.
pub struct Names {
    ids: FastMap<Rc<str>, Name>,
    strings: Vec<Rc<str>>,
}

impl Default for Names {
    fn default() -> Self {
        let mut n = Names { ids: FastMap::default(), strings: Vec::new() };
        for (s, name) in [("id", Name::ID), ("class", Name::CLASS), ("style", Name::STYLE), ("name", Name::NAME)] {
            assert_eq!(n.intern(s), name);
        }
        n
    }
}

impl Names {
    pub fn intern(&mut self, s: &str) -> Name {
        if let Some(&n) = self.ids.get(s) {
            return n;
        }
        let n = Name(self.strings.len() as u32);
        let s: Rc<str> = s.into();
        self.strings.push(s.clone());
        self.ids.insert(s, n);
        n
    }

    /// Szuka nazwy bez dodawania jej do słownika.
    pub fn get(&self, s: &str) -> Option<Name> {
        self.ids.get(s).copied()
    }

    pub fn str(&self, n: Name) -> &str {
        &self.strings[n.0 as usize]
    }
}

/// Wycinek bufora tekstu dokumentu.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Span {
    start: u32,
    len: u32,
}

#[derive(Clone, Copy, Debug)]
struct Attr {
    name: Name,
    value: Span,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Ns {
    Html,
    Svg,
    MathMl,
    /// Każda inna, także żadna. Może powstać tylko ze skryptu.
    Other,
}

/// Tryb zgodności wynikający z DOCTYPE. Wpływa na CSS i layout.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Quirks {
    #[default]
    No,
    Limited,
    Full,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NodeData {
    Document,
    /// Nazwa, a po niej ewentualnie identyfikatory: `html "public" "system"`.
    Doctype(Span),
    Element { ns: Ns, name: Name, attrs: u32, attr_count: u16 },
    Text(Span),
    Comment(Span),
    /// Instrukcja przetwarzania `<?cel dane?>`, zapisana jako `cel dane`.
    Pi(Span),
    /// Węzły bez wspólnego rodzica, np. korzeń cienia.
    Fragment,
}

#[derive(Clone, Copy, Debug)]
struct Node {
    parent: Option<NodeId>,
    first_child: Option<NodeId>,
    last_child: Option<NodeId>,
    prev: Option<NodeId>,
    next: Option<NodeId>,
    data: NodeData,
}

// Rozmiar węzła to obietnica tego modułu, więc pilnuje go kompilator.
const _: () = assert!(size_of::<Node>() == 32);

pub struct Document {
    nodes: Vec<Node>,
    attrs: Vec<Attr>,
    text: String,
    live: FastMap<NodeId, form::Live>,
    /// Pary gospodarz i korzeń cienia, zapisane w obie strony.
    shadows: FastMap<NodeId, NodeId>,
    /// Pary szablon i jego treść, zapisane w obie strony.
    templates: FastMap<NodeId, NodeId>,
    extra: FastMap<NodeId, edit::Extra>,
    /// Miejsca po zwolnionych węzłach.
    free: Vec<NodeId>,
    /// Bajty tekstu i atrybuty, do których nic już nie prowadzi.
    wasted: usize,
    lost: usize,
    /// Kandydaci dla `by_id` i `by_name`: węzły, które miały kiedyś taki `id` albo `name`.
    ids: Option<FastMap<Box<str>, Vec<NodeId>>>,
    /// Rośnie przy każdej zmianie, więc pozwala sprawdzić, czy wynik szukania jest aktualny.
    pub version: u64,
    pub names: Names,
    pub quirks: Quirks,
}

impl Default for Document {
    fn default() -> Self {
        Self::new()
    }
}

impl Document {
    pub fn new() -> Self {
        let mut doc = Document { nodes: Vec::new(), attrs: Vec::new(), text: String::new(), live: FastMap::default(), shadows: FastMap::default(), templates: FastMap::default(), extra: FastMap::default(), free: Vec::new(), wasted: 0, lost: 0, ids: None, version: 0, names: Names::default(), quirks: Quirks::No };
        doc.create(NodeData::Document);
        doc
    }

    fn create(&mut self, data: NodeData) -> NodeId {
        let node = Node { parent: None, first_child: None, last_child: None, prev: None, next: None, data };
        if let Some(id) = self.free.pop() {
            self.nodes[id.index()] = node;
            return id;
        }
        let id = NodeId::from_index(self.nodes.len());
        self.nodes.push(node);
        id
    }

    fn store(&mut self, s: &str) -> Span {
        let start = u32::try_from(self.text.len()).expect("za dużo tekstu w dokumencie");
        self.text.push_str(s);
        u32::try_from(self.text.len()).expect("za dużo tekstu w dokumencie");
        Span { start, len: s.len() as u32 }
    }

    fn slice(&self, s: Span) -> &str {
        &self.text[s.start as usize..(s.start + s.len) as usize]
    }

    pub fn create_element(&mut self, name: &str) -> NodeId {
        self.create_element_ns(Ns::Html, name)
    }

    pub fn create_element_ns(&mut self, ns: Ns, name: &str) -> NodeId {
        let name = self.names.intern(name);
        self.create(NodeData::Element { ns, name, attrs: self.attrs.len() as u32, attr_count: 0 })
    }

    /// Kopia węzła bez dzieci i bez miejsca w drzewie.
    pub fn clone_shallow(&mut self, n: NodeId) -> NodeId {
        let mut data = self.data(n);
        if let NodeData::Element { attrs, attr_count, .. } = &mut data {
            let old = *attrs as usize;
            *attrs = self.attrs.len() as u32;
            self.attrs.extend_from_within(old..old + *attr_count as usize);
        }
        let copy = self.create(data);
        if let Some(e) = self.extra.get(&n).cloned() {
            self.extra.insert(copy, e);
        }
        if let Some(l) = self.live.get(&n).cloned() {
            self.live.insert(copy, l);
        }
        for a in [Name::ID, Name::NAME] {
            if self.ids.is_some()
                && let Some(v) = self.attr_named(copy, a).map(str::to_owned)
            {
                self.note_id(copy, &v);
            }
        }
        copy
    }

    pub fn create_text(&mut self, s: &str) -> NodeId {
        let span = self.store(s);
        self.create(NodeData::Text(span))
    }

    pub fn create_comment(&mut self, s: &str) -> NodeId {
        let span = self.store(s);
        self.create(NodeData::Comment(span))
    }

    pub fn create_pi(&mut self, s: &str) -> NodeId {
        let span = self.store(s);
        self.create(NodeData::Pi(span))
    }

    pub fn create_doctype(&mut self, s: &str) -> NodeId {
        let span = self.store(s);
        self.create(NodeData::Doctype(span))
    }

    /// Kopia węzła z całym poddrzewem. Bez rekurencji, więc głębokość nie grozi przepełnieniem stosu.
    pub fn clone_deep(&mut self, n: NodeId) -> NodeId {
        let copy = self.clone_shallow(n);
        let (mut src, mut dst) = (n, copy);
        // Szablony w szablonach są rzadkie, a ich głębokość ogranicza parser.
        self.clone_contents(src, dst);
        loop {
            let (next, parent) = if let Some(c) = self.first_child(src) {
                (c, dst)
            } else {
                while src != n && self.next(src).is_none() {
                    (src, dst) = (self.parent(src).unwrap(), self.parent(dst).unwrap());
                }
                if src == n {
                    return copy;
                }
                (self.next(src).unwrap(), self.parent(dst).unwrap())
            };
            src = next;
            dst = self.clone_shallow(src);
            self.clone_contents(src, dst);
            self.append(parent, dst);
        }
    }

    fn clone_contents(&mut self, from: NodeId, to: NodeId) {
        if let Some(c) = self.contents(from) {
            let copy = self.clone_deep(c);
            self.templates.insert(to, copy);
            self.templates.insert(copy, to);
        }
    }

    pub fn data(&self, n: NodeId) -> NodeData {
        self.nodes[n.index()].data
    }
    pub fn parent(&self, n: NodeId) -> Option<NodeId> {
        self.nodes[n.index()].parent
    }
    pub fn first_child(&self, n: NodeId) -> Option<NodeId> {
        self.nodes[n.index()].first_child
    }
    pub fn last_child(&self, n: NodeId) -> Option<NodeId> {
        self.nodes[n.index()].last_child
    }
    pub fn prev(&self, n: NodeId) -> Option<NodeId> {
        self.nodes[n.index()].prev
    }
    pub fn next(&self, n: NodeId) -> Option<NodeId> {
        self.nodes[n.index()].next
    }

    pub fn element_name(&self, n: NodeId) -> Option<Name> {
        match self.data(n) {
            NodeData::Element { name, .. } => Some(name),
            _ => None,
        }
    }

    pub fn ns(&self, n: NodeId) -> Option<Ns> {
        match self.data(n) {
            NodeData::Element { ns, .. } => Some(ns),
            _ => None,
        }
    }

    pub fn tag(&self, n: NodeId) -> Option<&str> {
        self.element_name(n).map(|name| self.names.str(name))
    }

    /// Czy to element HTML o podanej nazwie.
    pub fn is_html(&self, n: NodeId, tag: &str) -> bool {
        self.ns(n) == Some(Ns::Html) && self.tag(n) == Some(tag)
    }

    pub fn is_comment(&self, n: NodeId) -> bool {
        matches!(self.data(n), NodeData::Comment(_) | NodeData::Pi(_))
    }

    /// Treść węzła, który nie ma dzieci: tekstu, komentarza, instrukcji lub doctype.
    pub fn text(&self, n: NodeId) -> Option<&str> {
        match self.data(n) {
            NodeData::Text(s) | NodeData::Comment(s) | NodeData::Pi(s) | NodeData::Doctype(s) => Some(self.slice(s)),
            _ => None,
        }
    }

    pub fn children(&self, n: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        std::iter::successors(self.first_child(n), |&c| self.next(c))
    }

    /// Przodkowie od rodzica w górę.
    pub fn ancestors(&self, n: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        std::iter::successors(self.parent(n), |&p| self.parent(p))
    }

    /// Potomkowie w kolejności dokumentu, bez samego `root`. Bez rekurencji i alokacji.
    pub fn descendants(&self, root: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        std::iter::successors(self.first_child(root), move |&n| {
            self.first_child(n).or_else(|| {
                std::iter::successors(Some(n), |&a| self.parent(a))
                    .take_while(|&a| a != root)
                    .find_map(|a| self.next(a))
            })
        })
    }

    pub fn text_content(&self, root: NodeId) -> String {
        if let Some(t) = self.text(root) {
            return t.to_owned();
        }
        self.descendants(root)
            .filter_map(|n| match self.data(n) {
                NodeData::Text(s) => Some(self.slice(s)),
                _ => None,
            })
            .collect()
    }

    pub fn append(&mut self, parent: NodeId, child: NodeId) {
        self.insert_before(parent, child, None);
    }

    /// Wstawia `child` przed `before`, a dla `None` na końcu. Wcześniej odpina go ze starego miejsca.
    pub fn insert_before(&mut self, parent: NodeId, child: NodeId, before: Option<NodeId>) {
        assert!(
            !std::iter::successors(Some(parent), |&a| self.parent(a)).any(|a| a == child),
            "węzeł nie może być własnym potomkiem"
        );
        if before == Some(child) {
            return;
        }
        assert!(before.is_none_or(|b| self.parent(b) == Some(parent)), "`before` nie jest dzieckiem `parent`");
        self.detach(child);
        self.version += 1;
        let prev = before.map_or(self.last_child(parent), |b| self.prev(b));
        let c = &mut self.nodes[child.index()];
        (c.parent, c.prev, c.next) = (Some(parent), prev, before);
        self.link(parent, prev, Some(child), true);
        self.link(parent, before, Some(child), false);
    }

    pub fn detach(&mut self, n: NodeId) {
        let Node { parent: Some(parent), prev, next, .. } = self.nodes[n.index()] else { return };
        self.version += 1;
        self.link(parent, prev, next, true);
        self.link(parent, next, prev, false);
        let node = &mut self.nodes[n.index()];
        (node.parent, node.prev, node.next) = (None, None, None);
    }

    /// Ustawia sąsiada węzła `at`, a gdy go brak, odpowiedni skraj listy dzieci.
    fn link(&mut self, parent: NodeId, at: Option<NodeId>, to: Option<NodeId>, forward: bool) {
        let node = &mut self.nodes[at.unwrap_or(parent).index()];
        *match (at.is_some(), forward) {
            (true, true) => &mut node.next,
            (true, false) => &mut node.prev,
            (false, true) => &mut node.first_child,
            (false, false) => &mut node.last_child,
        } = to;
    }

    /// Dopisuje tekst. Jeśli węzeł kończy bufor, rośnie w miejscu bez kopiowania.
    pub fn append_text(&mut self, n: NodeId, s: &str) {
        let NodeData::Text(old) = self.data(n) else { panic!("append_text wymaga węzła tekstowego") };
        let start = if (old.start + old.len) as usize == self.text.len() {
            old.start
        } else {
            let start = self.store("").start;
            self.text.extend_from_within(old.start as usize..(old.start + old.len) as usize);
            self.wasted += old.len as usize;
            start
        };
        let added = self.store(s);
        self.version += 1;
        self.nodes[n.index()].data = NodeData::Text(Span { start, len: added.start + added.len - start });
    }

    fn attr_slice(&self, n: NodeId) -> &[Attr] {
        match self.data(n) {
            NodeData::Element { attrs, attr_count, .. } => &self.attrs[attrs as usize..][..attr_count as usize],
            _ => &[],
        }
    }

    pub fn attrs(&self, n: NodeId) -> impl Iterator<Item = (Name, &str)> + '_ {
        self.attr_slice(n).iter().map(|a| (a.name, self.slice(a.value)))
    }

    pub fn attr(&self, n: NodeId, name: &str) -> Option<&str> {
        self.attr_named(n, self.names.get(name)?)
    }

    pub fn attr_named(&self, n: NodeId, name: Name) -> Option<&str> {
        self.attr_slice(n).iter().find(|a| a.name == name).map(|a| self.slice(a.value))
    }

    /// Whether any element may have this attribute. `true` can also come from one that is gone.
    pub fn uses_attr(&self, name: &str) -> bool {
        self.names.get(name).is_some_and(|name| self.attrs.iter().any(|a| a.name == name))
    }

    pub fn set_attr(&mut self, n: NodeId, name: &str, value: &str) {
        if self.wasted > SPARE {
            self.tidy();
        }
        let NodeData::Element { ns, name: tag, attrs, attr_count } = self.data(n) else { return };
        let name = self.names.intern(name);
        self.version += 1;
        if name == Name::ID || name == Name::NAME {
            self.note_id(n, value);
        }
        let value = self.store(value);
        let (start, end) = (attrs as usize, attrs as usize + attr_count as usize);
        if let Some(a) = self.attrs[start..end].iter_mut().find(|a| a.name == name) {
            self.wasted += a.value.len as usize;
            a.value = value;
            return;
        }
        let Some(attr_count) = attr_count.checked_add(1) else { return };
        // Atrybuty elementu muszą leżeć obok siebie: jeśli za nimi są cudze, przenosimy je na koniec.
        let start = if end == self.attrs.len() {
            start
        } else {
            let moved = self.attrs.len();
            self.attrs.extend_from_within(start..end);
            self.lost += end - start;
            moved
        };
        self.attrs.push(Attr { name, value });
        self.nodes[n.index()].data = NodeData::Element { ns, name: tag, attrs: start as u32, attr_count };
    }

    pub fn remove_attr(&mut self, n: NodeId, name: &str) {
        let (NodeData::Element { ns, name: tag, attrs, attr_count }, Some(name)) = (self.data(n), self.names.get(name)) else { return };
        let own = &mut self.attrs[attrs as usize..][..attr_count as usize];
        if let Some(i) = own.iter().position(|a| a.name == name) {
            self.wasted += own[i].value.len as usize;
            self.lost += 1;
            self.version += 1;
            own[i..].rotate_left(1);
            self.nodes[n.index()].data = NodeData::Element { ns, name: tag, attrs, attr_count: attr_count - 1 };
        }
    }

    /// Oddaje zapas pamięci. Warto wywołać po wczytaniu strony.
    pub fn shrink(&mut self) {
        self.nodes.shrink_to_fit();
        self.attrs.shrink_to_fit();
        self.text.shrink_to_fit();
    }

    /// Bajty zajęte przez zawartość dokumentu, bez słownika nazw.
    pub fn heap_bytes(&self) -> usize {
        self.nodes.capacity() * size_of::<Node>() + self.attrs.capacity() * size_of::<Attr>() + self.text.capacity()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(d: &Document, n: NodeId) -> Vec<&str> {
        d.children(n).filter_map(|c| d.tag(c)).collect()
    }

    #[test]
    fn wstawianie_przenoszenie_i_odpinanie() {
        let mut d = Document::new();
        let [a, b, c] = ["a", "b", "c"].map(|t| d.create_element(t));
        d.append(NodeId::ROOT, a);
        d.append(NodeId::ROOT, c);
        d.insert_before(NodeId::ROOT, b, Some(c));
        assert_eq!(tags(&d, NodeId::ROOT), ["a", "b", "c"]);
        d.append(NodeId::ROOT, a);
        assert_eq!(tags(&d, NodeId::ROOT), ["b", "c", "a"]);
        d.insert_before(NodeId::ROOT, a, Some(b));
        assert_eq!(tags(&d, NodeId::ROOT), ["a", "b", "c"]);
        d.detach(b);
        assert_eq!(tags(&d, NodeId::ROOT), ["a", "c"]);
        assert_eq!((d.prev(c), d.next(a), d.parent(b)), (Some(a), Some(c), None));
        d.detach(a);
        d.detach(c);
        assert_eq!((d.first_child(NodeId::ROOT), d.last_child(NodeId::ROOT)), (None, None));
    }

    #[test]
    fn potomkowie_nie_wychodza_poza_poddrzewo() {
        let mut d = Document::new();
        let [a, b, c, e] = ["a", "b", "c", "e"].map(|t| d.create_element(t));
        d.append(NodeId::ROOT, a);
        d.append(a, b);
        d.append(b, c);
        d.append(NodeId::ROOT, e);
        assert_eq!(d.descendants(NodeId::ROOT).collect::<Vec<_>>(), [a, b, c, e]);
        assert_eq!(d.descendants(a).collect::<Vec<_>>(), [b, c]);
        assert_eq!(d.descendants(c).count(), 0);
    }

    #[test]
    fn tekst_rosnie_w_miejscu_i_po_przeniesieniu() {
        let mut d = Document::new();
        let a = d.create_text("zaż");
        d.append_text(a, "ółć");
        let b = d.create_text("inny");
        d.append_text(a, " gęślą");
        assert_eq!((d.text(a), d.text(b)), (Some("zażółć gęślą"), Some("inny")));
    }

    #[test]
    fn atrybuty_przeplatane_miedzy_elementami() {
        let mut d = Document::new();
        let (a, b) = (d.create_element("a"), d.create_element("b"));
        d.set_attr(a, "id", "1");
        d.set_attr(b, "id", "2");
        d.set_attr(a, "class", "x");
        d.set_attr(a, "id", "3");
        assert_eq!((d.attr(a, "id"), d.attr(a, "class")), (Some("3"), Some("x")));
        assert_eq!((d.attr(b, "id"), d.attr(b, "class")), (Some("2"), None));
        d.remove_attr(a, "id");
        assert_eq!((d.attr(a, "id"), d.attr(a, "class"), d.attr(b, "id")), (None, Some("x"), Some("2")));
    }

    #[test]
    fn gleboka_kopia_jest_niezalezna() {
        let mut d = Document::new();
        let [a, b, c] = ["a", "b", "c"].map(|t| d.create_element(t));
        d.append(a, b);
        d.append(a, c);
        let t = d.create_text("x");
        d.append(b, t);
        let k = d.clone_deep(a);
        assert_eq!((tags(&d, k), d.text_content(k)), (vec!["b", "c"], "x".to_owned()));
        d.detach(b);
        assert_eq!(tags(&d, k), ["b", "c"]);
        assert_eq!(d.parent(k), None);
    }

    #[test]
    #[should_panic(expected = "własnym potomkiem")]
    fn cykl_jest_niemozliwy() {
        let mut d = Document::new();
        let (a, b) = (d.create_element("a"), d.create_element("b"));
        d.append(a, b);
        d.append(b, a);
    }
}
