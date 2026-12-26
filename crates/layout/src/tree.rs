//! Drzewo pudełek: DOM i style zamienione na strukturę, którą da się układać.

use crate::{Rest, bidi, quotes::pairs, turn::Turn};
use rf_css::{
    Cascade, Color, Len, Paint, Pseudo, State, Style,
    cascade::blockify,
    counter::Numbering,
    style::{Align, Blend, BorderStyle, Contain, Content, Display, Emphasis, Float, Gradient, Image, ListStyle, Position, Sink, Size, TextAlign, TextTransform, WhiteSpace},
};
use crate::fragment::Piece;
use rf_dom::{Control, Document, FastMap, NodeData, NodeId, Ns};
use std::{collections::{HashMap, HashSet}, rc::Rc};

pub type Id = usize;

/// Kolor zaznaczenia, gdy strona nie podała `accent-color`.
pub const ACCENT: Color = Color::rgb(0, 0x75, 0xFF);

/// The colour of what is switched on in a control.
pub fn accent(s: &Style) -> Color {
    s.accent.unwrap_or(if s.dark { Color::rgb(0x99, 0xC8, 0xFF) } else { ACCENT })
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// Kontener z dziećmi blokowymi.
    Block,
    /// Kontener wierszy: wszystkie dzieci są śródliniowe.
    Lines,
    /// Element śródliniowy, np. `<a>` lub `<b>`.
    Inline,
    Text(Rc<str>),
    Break,
    /// Obraz lub inna treść z własnym rozmiarem.
    Replaced,
    Flex,
    Grid,
    /// Para z ruby: wiersz podstawy i dopisek nad nim.
    Ruby,
    Table,
    RowGroup,
    Row,
    Cell { colspan: usize, rowspan: usize },
    /// `<col>` albo `<colgroup>`: daje kolumnom szerokość i tło, sama nic nie zawiera.
    Column { span: usize },
    /// Zewnętrzna część elementu, który pisze w innym kierunku niż otoczenie. Jedyne dziecko układa jego treść.
    Turn(Turn),
}

/// Kontrolka, której część rysuje przeglądarka, a nie CSS strony.
/// Do rysowania służy tylko, gdy `Style::native`, a wymiary daje zawsze.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Widget {
    #[default]
    None,
    /// Pole tekstowe w jednym wierszu: przycina tekst i przesuwa go za kursorem.
    /// `size` to liczba znaków, a zero oznacza pole daty.
    Field { size: f32 },
    Area { cols: f32, rows: f32 },
    /// Przycisk i opis wybranego pliku.
    File,
    Check { round: bool, on: bool, off: bool },
    /// Trzyma treść pośrodku. Rysuje go zwykły CSS.
    Button,
    /// Lista rozwijana ze strzałką.
    Select,
    /// Lista, która pokazuje kilka pozycji naraz.
    List { rows: f32 },
    /// Suwak z położeniem od 0 do 1.
    Range { at: f32, off: bool },
    Color(Color),
    /// `<progress>` albo `<meter>`. Bez `at` nie wiadomo, ile już zrobiono.
    Bar { at: Option<f32>, color: Color },
    /// Zestaw pól, którego górną ramkę przerywa `Legend`.
    Fieldset,
    Legend,
    /// Punktor w treści (`list-style-position: inside`).
    Symbol(ListStyle),
}

/// Znacznik punktu listy z własnym stylem (`::marker`).
#[derive(Clone, Debug)]
pub struct Marker {
    pub style: Rc<Style>,
    pub mark: Mark,
    /// O ile elementy pływające odsuwają pierwszy wiersz.
    pub shift: f32,
    /// Whether an image touches the text.
    tight: bool,
}

impl Marker {
    /// Distance between an image and the text.
    pub fn gap(&self) -> f32 {
        if self.tight { 0.0 } else { 7.0 }
    }
}

impl PartialEq for Marker {
    /// Przesunięcie wynika z układu, więc nie rozróżnia znaczników.
    fn eq(&self, o: &Marker) -> bool {
        self.mark == o.mark && self.style == o.style
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Mark {
    Text(Rc<str>),
    /// Punktor rysowany jako kształt, a nie litera.
    Symbol(ListStyle),
    Image(Rc<str>, (f32, f32)),
    /// Kwadrat o boku równym rozmiarowi pisma punktu listy.
    Gradient(Rc<Gradient>),
}

fn is_symbol(k: ListStyle) -> bool {
    matches!(k, ListStyle::Disc | ListStyle::Circle | ListStyle::Square | ListStyle::Open | ListStyle::Closed)
}

/// Krawędzie w kolejności: góra, prawo, dół, lewo.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Edges {
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub left: f32,
}

impl Edges {
    pub fn h(&self) -> f32 {
        self.left + self.right
    }
    pub fn v(&self) -> f32 {
        self.top + self.bottom
    }
}

#[derive(Debug)]
pub struct Box {
    pub node: Option<NodeId>,
    pub style: Rc<Style>,
    pub kind: Kind,
    pub children: Vec<Id>,
    /// Położenie obramowania. W trakcie układania względem rodzica, na końcu względem strony.
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub border: Edges,
    pub padding: Edges,
    pub margin: Edges,
    pub lines: Vec<crate::inline::Line>,
    /// Linia bazowa pierwszego wiersza względem góry pudełka.
    pub baseline: Option<f32>,
    /// Punktor lub numer poza treścią `<li>`.
    pub marker: Option<std::boxed::Box<Marker>>,
    pub widget: Widget,
    /// Naturalny rozmiar treści: obrazu albo pola formularza.
    pub natural: Option<Natural>,
    /// Najmniejsza i największa sensowna szerokość, liczone raz.
    pub(crate) intrinsic: Option<(f32, f32)>,
    /// Whether they were counted inside a box that hugs its content, and inside columns.
    pub(crate) packed: (bool, bool),
    /// Element flex albo grid: jego marginesy i elementy pływające nie wychodzą na zewnątrz.
    pub(crate) item: bool,
    /// An inline element with a block inside. It is no containing block for its content, and its style is that of an
    /// anonymous block, so nothing may inherit from it.
    pub opened: bool,
    /// Tabela albo komórka, której obramowanie maluje tabela jako wspólne linie.
    pub merged: bool,
    /// Obejmuje tabelę i jej podpisy.
    pub(crate) captioned: bool,
    /// Leży za punktem ucięcia `line-clamp`, więc go nie widać.
    pub clamped: bool,
    /// Wysokość nie wynika z treści, więc dolne marginesy dzieci zostają w środku.
    pub(crate) closed: bool,
    /// What the content is laid out for: a hash of the room and of the floats around. Zero when that can't be told.
    /// For a text it is a hash of the source before its white space collapsed.
    pub(crate) key: u64,
    /// How far above the box its layout looked for floats.
    pub(crate) reach: f32,
    /// Whether the layout asked for a percentage height, and whether it got no answer.
    pub(crate) asked: bool,
    pub(crate) missed: bool,
    /// Whether floats from the inside stay on for what stands below.
    pub(crate) leaks: bool,
    /// Whether something inside is out of flow, so its place may depend on boxes further up.
    pub(crate) free: bool,
    /// Neither depends on counters and quotes from before the element nor changes them further on.
    pub(crate) alone: bool,
    /// The element or something inside it is divided into columns.
    pub(crate) striped: bool,
    /// Pushed by `clear` below a float, so its margins don't join those above.
    pub(crate) cleared: bool,
    /// The last pass gave the content its place on the page. It leaves out what `line-clamp` cuts off.
    pub(crate) placed: bool,
}

impl Box {
    pub fn seen(&self) -> bool {
        self.style.visible && !self.clamped
    }

    pub(crate) fn new(node: Option<NodeId>, style: Rc<Style>, kind: Kind, children: Vec<Id>) -> Box {
        let edges = Edges::default();
        Box {
            node,
            style,
            kind,
            children,
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0,
            border: edges,
            padding: edges,
            margin: edges,
            lines: Vec::new(),
            baseline: None,
            marker: None,
            widget: Widget::None,
            natural: None,
            intrinsic: None,
            packed: (false, false),
            item: false,
            opened: false,
            merged: false,
            captioned: false,
            clamped: false,
            closed: false,
            key: 0,
            reach: 0.0,
            asked: false,
            missed: false,
            leaks: false,
            free: false,
            alone: false,
            striped: false,
            cleared: false,
            placed: false,
        }
    }
}

/// Odcinek wspólnej krawędzi komórek. Położenie liczone od rogu tabeli.
#[derive(Clone, Debug)]
pub struct Rule {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub horizontal: bool,
    pub style: BorderStyle,
    pub color: Color,
}

/// What the layout learned about boxes and what only a few of them need.
#[derive(Default)]
pub(crate) struct Notes {
    pub anchors: HashMap<Id, crate::block::Anchor>,
    /// Boxes out of flow without edges which don't simply begin where they would in the flow.
    pub leans: HashMap<Id, crate::block::Lean>,
    /// First and last baselines of flex containers, grids and columns.
    pub bases: HashMap<Id, (Option<f32>, Option<f32>)>,
    /// How far down `position: relative` moved a box by a percentage. What it was a percentage of can't be told later.
    pub shifts: HashMap<Id, f32>,
    /// Grid areas of further descendants with `position: absolute`: the grid and the area from the inner corner of its border.
    pub areas: HashMap<Id, (Id, (crate::block::Side, crate::block::Side))>,
    /// Where a box out of flow would stand in the flow, relative to its parent.
    pub still: HashMap<Id, (f32, f32)>,
    /// The container height with which widths that depend on it were measured.
    pub measured: HashMap<Id, Option<f32>>,
    /// Height and baseline of boxes for the rooms that their parents tried.
    pub sizes: FastMap<(Id, crate::block::Room), crate::block::Known>,
    /// Last baselines for such rooms. They can only be read from finished content, so without this every level of nested
    /// grids aligned to them would lay out the next one twice.
    pub lasts: HashMap<(Id, crate::block::Room), Option<f32>>,
}

/// Whether there is, or was, a box on the page that needs special care when others change.
#[derive(Clone, Copy, Default)]
pub(crate) struct Odd {
    pub elusive: bool,
}

pub type Leads = HashMap<Id, Vec<(Id, Rc<Style>)>>;

#[derive(Default)]
pub struct Tree {
    pub boxes: Vec<Box>,
    /// Linie tabel z `border-collapse`.
    pub rules: HashMap<Id, Vec<Rule>>,
    pub root: Id,
    /// Wysokość dopisku ruby przy wierszu podstawy i czy stoi on pod nią.
    pub noted: HashMap<Id, (f32, bool)>,
    /// Części pudełek przeciętych między kolumny. `x` i `y` takiego pudełka to róg pierwszej części, a `h` ich łączna wysokość.
    pub pieces: HashMap<Id, Vec<Piece>>,
    /// Numer kolumny pudełek z układu wielokolumnowego i dla każdej kolumny numer kolumny, w której leży jej kontener.
    pub ports: HashMap<Id, u32>,
    pub columns: Vec<u32>,
    /// Rozmiar okna, dla którego powstał układ.
    pub viewport: (f32, f32),
    /// Elementy, które przesuwają się za kotwicami, i te, które ukrywa `position-visibility`.
    pub followers: HashMap<Id, crate::attach::Follow>,
    pub unseen: HashSet<Id>,
    /// Elementy pływające w pudełkach z `line-clamp`, których dół je przycina.
    pub trimmed: HashMap<Id, Id>,
    /// Policzone ścieżki siatek.
    pub grids: HashMap<Id, crate::grid::Laid>,
    /// Style pierwszego wiersza z `::first-line`: dla pudełka z wierszami ono samo i to, co w nim śródliniowe.
    pub leads: Leads,
    /// What counters are after an element that started them, when it is not simply what its own rules say, and what those from
    /// outside have to be before it so that it comes out the same.
    pub(crate) counts: HashMap<Id, Vec<Tally>>,
    pub(crate) odd: Odd,
    /// Styles of boxes placed next to anchors as the page gave them. In their boxes the edges are already counted.
    pub(crate) given: HashMap<Id, Rc<Style>>,
    /// Boxes left behind by earlier versions of the page.
    pub(crate) wasted: usize,
    /// How many times the last layout had to lay out a box.
    pub laid: usize,
    /// How many boxes it looked at to find out which margins meet.
    pub margins: usize,
    /// Set when the last change didn't touch the layout: the boxes that only got a new look, with their previous styles.
    pub painted: Option<Vec<(Id, Rc<Style>)>>,
    /// The boxes that were laid out anew by a change that stayed inside them. The rest of the tree is as it was.
    pub anew: Vec<Id>,
    /// For each box, whether all that is in it still lies in it as at the last [`Tree::planned`]. Boxes past the end are new.
    pub(crate) settled: Vec<bool>,
    /// A box that looks different from the outside than the boxes around it think.
    pub(crate) torn: Option<Id>,
    /// What the next layout of the page may use again.
    pub(crate) notes: Notes,
    /// Czy na stronie jest pismo pionowe. Bez niego nie działa nic z modułu `turn`.
    pub(crate) vertical: bool,
    /// Czy na stronie jest ruby albo `text-emphasis`. Bez nich nikt nie liczy wolnego miejsca między wierszami.
    pub(crate) annotated: bool,
    /// Elements with `display: contents`, now or before: what is in them has boxes, though they have none.
    pub(crate) boxless: HashSet<NodeId>,
    /// Kierunek pisma całej strony.
    pub flow: Turn,
    /// Czy treść strony rośnie w lewo i w górę.
    pub back: (bool, bool),
}

impl Box {
    /// Clears what the parent decides. Before that a new box has nothing there, and measuring looks at it.
    pub(crate) fn detach(&mut self) {
        (self.x, self.y) = (0.0, 0.0);
        (self.padding, self.margin) = Default::default();
        // Shared borders come from the whole table.
        if !self.merged {
            self.border = Default::default();
        }
    }

    pub(crate) fn is_columns(&self) -> bool {
        // The options of a `<select>` are no text to divide. Chrome doesn't either.
        self.style.multicol() && matches!(self.kind, Kind::Block | Kind::Lines | Kind::Cell { .. }) && !matches!(self.widget, Widget::Select | Widget::List { .. })
    }
}

impl Tree {
    /// Styl części wiersza `line` pudełka `holder`: w pierwszym może obowiązywać `::first-line`.
    pub fn line_style(&self, (holder, line): (Id, usize), owner: Id) -> &Rc<Style> {
        let lead = self.leads.get(&holder).filter(|_| line == 0).and_then(|l| l.iter().find(|s| s.0 == owner));
        lead.map_or(&self.boxes[owner].style, |s| &s.1)
    }

    /// Styl tekstu z tego wiersza. Wielokropek, czyli tekst samego pudełka z wierszami, nie należy do `::first-line`.
    pub fn text_style(&self, row: (Id, usize), owner: Id) -> &Rc<Style> {
        if owner == row.0 { &self.boxes[owner].style } else { self.line_style(row, owner) }
    }

    pub(crate) fn add(&mut self, style: Rc<Style>, kind: Kind, children: Vec<Id>) -> Id {
        self.boxes.push(Box::new(None, style, kind, children));
        self.boxes.len() - 1
    }

    pub fn is_out_of_flow(&self, id: Id) -> bool {
        matches!(self.boxes[id].style.position, Position::Absolute | Position::Fixed) && !matches!(self.boxes[id].kind, Kind::Text(_) | Kind::Break)
    }

    /// The box of `<body>`, when its background and `overflow` can go over to the whole page.
    pub fn body(&self) -> Option<Id> {
        let open = |i: &Id| !self.boxes[*i].style.rare.contain.any;
        self.trunk().filter(open).filter(|_| open(&self.root))
    }

    /// The box of `<body>`.
    pub(crate) fn trunk(&self) -> Option<Id> {
        let mut at = &self.boxes[self.root];
        // A `<body>` that is an inline element lies in an anonymous box of lines.
        loop {
            let c = at.children.iter().copied().find(|&c| self.boxes[c].node.is_some() || !self.boxes[c].children.is_empty())?;
            at = &self.boxes[c];
            if at.node.is_some() {
                return Some(c);
            }
        }
    }

    /// Pudełko, którego `overflow` dotyczy okna: `<html>`, a gdy ten go nie ustawia, `<body>`.
    pub fn page(&self) -> Id {
        [self.root].into_iter().chain(self.body()).find(|&i| self.boxes[i].style.overflow_hidden()).unwrap_or(self.root)
    }

    /// Legenda, która przerywa górną ramkę zestawu pól.
    pub fn legend(&self, id: Id) -> Option<Id> {
        let b = &self.boxes[id];
        let own = |&c: &Id| self.boxes[c].widget == Widget::Legend && !self.is_float(c) && !self.is_out_of_flow(c);
        (b.widget == Widget::Fieldset && b.kind == Kind::Block).then(|| b.children.iter().copied().find(own))?
    }

    pub fn is_float(&self, id: Id) -> bool {
        self.boxes[id].style.float != Float::None && !matches!(self.boxes[id].kind, Kind::Text(_) | Kind::Break)
    }

    pub fn is_inline_level(&self, id: Id) -> bool {
        let b = &self.boxes[id];
        matches!(b.kind, Kind::Text(_) | Kind::Break | Kind::Inline)
            || matches!(
                b.style.display,
                Display::Inline | Display::InlineBlock | Display::InlineFlex | Display::InlineGrid | Display::InlineGridLanes | Display::InlineTable | Display::Ruby
            )
    }

    fn in_flow_block(&self, id: Id) -> bool {
        !self.is_inline_level(id) && !self.is_float(id) && !self.is_out_of_flow(id)
    }

    pub(crate) fn is_blank_text(&self, id: Id) -> bool {
        let b = &self.boxes[id];
        matches!(&b.kind, Kind::Text(t) if collapses(b.style.white_space) && t.chars().all(|c| c.is_ascii_whitespace()))
    }
}

pub fn collapses(w: WhiteSpace) -> bool {
    matches!(w, WhiteSpace::Normal | WhiteSpace::Nowrap | WhiteSpace::PreLine)
}

/// Naturalne wymiary treści. Rysunek wektorowy może znać tylko proporcje albo nic.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Natural {
    pub w: Option<f32>,
    pub h: Option<f32>,
    pub ratio: Option<f32>,
}

impl Natural {
    /// To samo po zamianie osi.
    pub(crate) fn turned(self) -> Natural {
        Natural { w: self.h, h: self.w, ratio: self.ratio.map(|r| 1.0 / r) }
    }

    /// The size under a `zoom`.
    pub fn by(self, k: f32) -> Natural {
        Natural { w: self.w.map(|w| w * k), h: self.h.map(|h| h * k), ratio: self.ratio }
    }

    pub fn fixed(w: f32, h: f32) -> Natural {
        Natural { w: Some(w), h: Some(h), ratio: (w > 0.0 && h > 0.0).then(|| w / h) }
    }

    /// Rozmiar w obszarze, który nie narzuca własnego: brakujące wymiary wynikają z proporcji albo z obszaru.
    pub fn within(&self, area: (f32, f32)) -> (f32, f32) {
        match (self.w, self.h, self.ratio) {
            (Some(w), Some(h), _) => (w, h),
            (Some(w), None, r) => (w, r.map_or(area.1, |r| w / r)),
            (None, Some(h), r) => (r.map_or(area.0, |r| h * r), h),
            (None, None, Some(r)) => (area.0.min(area.1 * r), area.1.min(area.0 / r)),
            (None, None, None) => area,
        }
    }
}

/// Rozmiar treści zewnętrznej, np. pobranego obrazu.
/// Dostaje element i adres obrazu z `content`, a bez adresu chodzi o obraz samego elementu.
pub type NaturalOf<'a> = &'a dyn Fn(NodeId, Option<&str>) -> Option<Natural>;

pub struct Builder<'a> {
    pub doc: &'a Document,
    pub cascade: &'a mut Cascade,
    pub state: &'a State,
    pub natural: NaturalOf<'a>,
    boxes: Vec<Box>,
    leads: Leads,
    vertical: bool,
    annotated: bool,
    boxless: HashSet<NodeId>,
    quotes: usize,
    counters: Vec<Counter>,
    /// Liczniki sprzed tego miejsca można czytać, ale zmiana zakłada nowy (`contain: style`).
    fence: usize,
    /// Głębokość bieżącego elementu, od której zależy zasięg liczników.
    level: usize,
    /// In how many elements the current one lies.
    deep: usize,
    /// In how many elements with columns the current one lies, and whether there are any in what was built of it.
    strips: usize,
    striped: bool,
    /// How many elements were begun. Tells whether a counter was started inside the current one.
    elements: usize,
    /// The counters from outside that were read or changed in the elements that are still open, each once.
    touches: Vec<Touch>,
    /// The names of the counter of lists and of the depth of quotations.
    names: (Rc<str>, Rc<str>),
    /// Values with which counters left the elements that started them, if their content changed them.
    counts: HashMap<Id, Vec<Tally>>,
    /// Elementy śródliniowe zamienione na bloki, bo mają bloki w środku.
    split: Vec<Id>,
    /// Markers standing in the text.
    markers: Vec<Id>,
    /// The latest style of a numbered item and the style of its marker.
    numbers: Option<(Rc<Style>, Rc<Style>)>,
    /// Czy budowany element jest dzieckiem kontenera flex lub grid, a więc blokiem.
    item: bool,
    odd: Odd,
    kept: Option<Kept<'a>>,
    /// How many elements to take, from the start of the document.
    most: usize,
    /// Whether the current element may use old boxes of its children.
    grafts: bool,
    /// Whom to show the old tree, and the tree. When the new one is built behind it, its boxes stand at the front of `boxes`.
    rest: Option<(&'a mut Tree, Rest<'a>)>,
    behind: bool,
}

/// An element inside of so many others has no boxes. The layout and the painting go into the tree by calling themselves, so a page
/// that a script builds deep enough would end the stack. The HTML parser doesn't go deeper than 512.
const DEEPEST: usize = 640;

/// Columns inside of so many others are not divided. Every container tries out several heights and lays out all inside it for each,
/// so the time doubles with every level.
const STRIPS: usize = 4;

/// `Rest` is called every so many elements.
const BREATH: usize = if cfg!(debug_assertions) { 1 } else { 32 };

fn lays_items(s: &Style) -> bool {
    matches!(s.display, Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid | Display::GridLanes | Display::InlineGridLanes)
}

struct Counter {
    name: Rc<str>,
    level: usize,
    value: i32,
    /// The element that started it.
    by: usize,
}

/// A counter as an element found it, when the element read it or changed it.
struct Touch {
    name: Rc<str>,
    /// The element that started the counter, zero for the page.
    by: usize,
    /// `None` when more than the value of one counter decided.
    before: Option<i32>,
    /// By the rules of the element itself, which are always followed, and not by something in it.
    own: bool,
}

/// How deep the quotations are is a counter, too. No rule can give this name to one.
const QUOTES: &str = "\"";

/// What an element did to a counter: the value it began with, when that matters inside, and the value it left.
type Tally = (Rc<str>, Option<i32>, i32);

/// What changed in the document since the last layout. The rest of the old tree stays as it is.
#[derive(Default)]
pub struct Changes {
    /// Elements to look at again. The ones inside them come out as before.
    pub nodes: HashSet<NodeId>,
    /// Elements to look at again with everything inside. Among them have to be those that came from another place, because
    /// other rules can reach into them there.
    pub deep: HashSet<NodeId>,
    /// Whether only their styles could have changed, and not what is in them.
    pub looks: bool,
}

/// Boxes of the old tree that the new one can use as they are.
struct Kept<'a> {
    changes: &'a Changes,
    /// Elements with a change in them or in something inside.
    open: HashSet<NodeId>,
    /// The box of every element.
    boxes: Vec<Option<std::num::NonZeroU32>>,
}

impl Kept<'_> {
    fn new<'a, 'b>(doc: &Document, old: impl Iterator<Item = (Id, &'b Box)>, changes: &'a Changes) -> Kept<'a> {
        let mut open: HashSet<NodeId> = HashSet::new();
        for &n in changes.nodes.iter().chain(&changes.deep) {
            // Above an element that is already there everything is.
            let path = std::iter::once(n).chain(doc.flat_ancestors(n));
            path.take_while(|&n| open.insert(n)).for_each(drop);
        }
        let mut boxes = Vec::new();
        for (i, b) in old {
            if let Some(n) = b.node.filter(|_| !matches!(b.kind, Kind::Text(_))) {
                if n.index() >= boxes.len() {
                    boxes.resize(n.index() + 1, None);
                }
                boxes[n.index()] = std::num::NonZeroU32::new(i as u32 + 1);
            }
        }
        Kept { changes, open, boxes }
    }

    fn get(&self, n: NodeId) -> Option<Id> {
        Some(self.boxes.get(n.index()).copied().flatten()?.get() as Id - 1)
    }
}

/// Builds the boxes of the page behind those already in the tree. With `changes` it uses the old boxes of whatever stayed the same.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build(tree: &mut Tree, doc: &Document, cascade: &mut Cascade, state: &State, natural: NaturalOf, changes: Option<&Changes>, most: usize, rest: Option<Rest>, aside: &mut Option<Tree>) -> Option<()> {
    let html = doc.children(NodeId::ROOT).find(|&n| doc.element_name(n).is_some())?;
    let kept = changes.map(|c| Kept::new(doc, tree.boxes.iter().enumerate(), c));
    let mut b = Builder::over(tree, doc, cascade, state, natural, kept);
    (b.most, b.behind) = (most, aside.is_none());
    if let Some(r) = rest {
        b.rest = Some((aside.as_mut().unwrap_or(tree), r));
    }
    let mut out = Vec::new();
    b.child(html, None, &mut out);
    let made = b.made();
    tree.take(made);
    let [root] = out[..] else { return None };
    tree.root = root;
    if tree.boxes[root].kind == Kind::Inline {
        tree.boxes[root].kind = Kind::Lines;
    }
    Some(())
}

/// Builds the box of `n` behind those already in the tree, to take the place of the box `was`.
pub(crate) fn rebuild(tree: &mut Tree, ask: &mut crate::Ask, changes: &Changes, n: NodeId, parent: Option<&Rc<Style>>, was: Id) -> Option<Id> {
    let inside = tree.descendants(was);
    let kept = Kept::new(ask.doc, inside.into_iter().map(|i| (i, &tree.boxes[i])), changes);
    let item = tree.boxes[was].item;
    let mut b = Builder::over(tree, ask.doc, ask.cascade, ask.state, ask.natural, Some(kept));
    b.item = item;
    b.deep = b.doc.flat_ancestors(n).count();
    let mut out = Vec::new();
    b.child(n, parent, &mut out);
    let made = b.made();
    tree.take(made);
    if let [id] = out[..] { Some(id) } else { None }
}

fn hex(s: &str) -> Option<Color> {
    let v = u32::from_str_radix(s.strip_prefix('#').filter(|s| s.len() == 6)?, 16).ok()?;
    Some(Color::rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

/// Przenosi wartość z klona stylu, gdy trzeba zmienić pojedyncze pole.
pub(crate) fn with_display(style: &Rc<Style>, display: Display) -> Rc<Style> {
    if style.display == display { style.clone() } else { Rc::new(Style { display, ..(**style).clone() }) }
}

fn undivided(style: &Style) -> Rc<Style> {
    let mut s = style.clone();
    let r = Rc::make_mut(&mut s.rare);
    (r.column_count, r.column_width, r.column_height) = (None, None, None);
    Rc::new(s)
}

/// What a builder leaves for the tree.
type Made = (Vec<Box>, HashMap<Id, Vec<Tally>>, Odd, Leads, bool, bool, HashSet<NodeId>);

impl Tree {
    /// Whether nothing in the box has changed since the last [`Tree::planned`], though all of it may have moved together.
    pub fn is_settled(&self, id: Id) -> bool {
        self.settled.get(id) == Some(&true)
    }

    /// Whether the boxes still have the numbers they had at the last [`Tree::planned`].
    pub fn has_settled(&self) -> bool {
        !self.settled.is_empty()
    }

    /// Notes that whoever paints the tree knows it as it is now.
    pub fn planned(&mut self) {
        self.settled.clear();
        self.settled.resize(self.boxes.len(), true);
    }

    pub(crate) fn unsettle(&mut self, id: Id) {
        self.settled.get_mut(id).into_iter().for_each(|s| *s = false);
    }

    fn take(&mut self, made: Made) {
        (self.boxes, self.counts, self.odd, self.leads, self.vertical, self.annotated, self.boxless) = made;
    }
}

impl<'a> Builder<'a> {
    /// Takes the boxes out of the tree and builds behind them.
    fn over(tree: &mut Tree, doc: &'a Document, cascade: &'a mut Cascade, state: &'a State, natural: NaturalOf<'a>, kept: Option<Kept<'a>>) -> Self {
        let (boxes, counts) = (std::mem::take(&mut tree.boxes), std::mem::take(&mut tree.counts));
        Builder { doc, cascade, state, natural, boxes, counts, leads: HashMap::new(), vertical: false, annotated: kept.is_some() && tree.annotated, boxless: std::mem::take(&mut tree.boxless), quotes: 0, counters: Vec::new(), fence: 0, level: 0, deep: 0, strips: 0, striped: false, elements: 0, touches: Vec::new(), names: ("list-item".into(), QUOTES.into()), split: Vec::new(), markers: Vec::new(), numbers: None, item: false, odd: tree.odd, grafts: kept.is_some(), kept, most: usize::MAX, rest: None, behind: true }
    }

    fn made(self) -> Made {
        (self.boxes, self.counts, self.odd, self.leads, self.vertical, self.annotated, self.boxless)
    }
}

impl Builder<'_> {
    fn push(&mut self, node: Option<NodeId>, style: Rc<Style>, kind: Kind, children: Vec<Id>) -> Id {
        self.vertical |= style.writing_mode.vertical();
        self.odd.elusive |= crate::reuse::elusive(&style);
        self.annotated |= kind == Kind::Ruby || style.display == Display::Ruby || style.rare.emphasis != Emphasis::None;
        if self.boxes.len() == self.boxes.capacity() {
            // The old tree is in front, so doubling would take the place of three more.
            self.boxes.reserve_exact(self.boxes.len() / 8 + 64);
        }
        self.boxes.push(Box::new(node, style, kind, children));
        self.boxes.len() - 1
    }

    /// Pudełko bez elementu, które grupuje dzieci rodzica.
    fn anonymous(&mut self, parent: &Style, display: Display, kind: Kind, children: Vec<Id>) -> Id {
        let mut style = Style::anonymous(parent, display);
        if kind == Kind::Lines && parent.rare.unicode_bidi != style.rare.unicode_bidi {
            // Kierunek narzucony blokowi dotyczy tekstu, który leży wprost w nim.
            Rc::make_mut(&mut style.rare).unicode_bidi = parent.rare.unicode_bidi;
        }
        self.push(None, Rc::new(style), kind, children)
    }

    fn text(&mut self, node: Option<NodeId>, parent: &Rc<Style>, s: &str) -> Id {
        let id = self.push(node, parent.clone(), Kind::Text(s.into()), Vec::new());
        self.boxes[id].key = crate::reuse::hash(s);
        id
    }

    fn children_of(&mut self, n: NodeId, style: &Rc<Style>) -> Vec<Id> {
        let mut out = Vec::new();
        // Bez pudełka nie ma też osobnego zasięgu, więc liczniki widać u sąsiadów, także przez `<slot>`.
        let level = (style.display != Display::Contents) as usize;
        self.level += level;
        let outer = (self.quotes, self.fence);
        if style.rare.contain.style {
            self.fence = self.counters.len();
        }
        let (item, grafts) = (self.item, self.grafts);
        if let Some(k) = &self.kept {
            // A first letter lies in the boxes of the content, and an element that changed may have lost its rule.
            let letters = self.cascade.knows(Pseudo::FirstLetter);
            let lettered = letters && (k.changes.nodes.contains(&n) || self.cascade.pseudo(self.doc, n, Pseudo::FirstLetter, style, self.state).is_some());
            self.grafts &= !lettered && !k.changes.deep.contains(&n);
        }
        // `display: contents` nie ma pudełka, więc jego dzieci należą do wyższego kontenera.
        if style.display != Display::Contents {
            self.item = lays_items(style);
        }
        self.pseudo(n, Pseudo::Before, style, &mut out);
        if self.doc.control(n) == Some(Control::File)
            && let Some(s) = self.cascade.pseudo(self.doc, n, Pseudo::FileButton, style, self.state).filter(|s| s.display != Display::None)
        {
            let label = self.text(None, &s, if self.doc.attr(n, "multiple").is_some() { "Choose files" } else { "Choose file" });
            self.container(None, s, vec![label], &mut out);
        }
        if self.slider(n, style, &mut out) {
            // Its parts are the whole content.
        } else if let Some(v) = self.control_text(n) {
            // Spaces in a text area are what the user typed, so no style may collapse them.
            let kept = match style.white_space {
                WhiteSpace::Normal | WhiteSpace::PreLine => Some(WhiteSpace::PreWrap),
                WhiteSpace::Nowrap => Some(WhiteSpace::Pre),
                _ => None,
            };
            let kept = kept.filter(|_| self.doc.control(n) == Some(Control::TextArea)).map(|w| Rc::new(Style { white_space: w, ..(**style).clone() }));
            let style = kept.as_ref().unwrap_or(style);
            out.push(self.text(Some(n), style, &v.0));
            if v.1 {
                let placeholder = self.cascade.pseudo(self.doc, n, Pseudo::Placeholder, style, self.state);
                let id = *out.last().unwrap();
                let mut hint = placeholder.unwrap_or(style.clone());
                if hint.opacity < 1.0 {
                    // Podpowiedź to sam tekst bez własnego pudełka, więc przezroczystość niesie jego kolor.
                    let s = Rc::make_mut(&mut hint);
                    s.color.a = (f32::from(s.color.a) * s.opacity).round() as u8;
                }
                self.boxes[id].style = hint;
            }
        } else {
            let doc = self.doc;
            if doc.is_html(n, "details") { self.folding(n, style, &mut out) } else { self.flow(doc.flat_children(n), style, style, &mut out) }
        }
        self.pseudo(n, Pseudo::After, style, &mut out);
        // Licznik działa u rodzeństwa i potomków, więc kończy się razem z listą dzieci.
        if level > 0 {
            self.counters.retain(|c| c.level < self.level);
        }
        self.level -= level;
        if style.rare.contain.style {
            (self.quotes, self.fence) = outer;
        }
        (self.item, self.grafts) = (item, grafts);
        out
    }

    /// The boxes of nodes inside an element with this style. `text` is the style of its bare text.
    fn flow(&mut self, nodes: impl Iterator<Item = NodeId>, style: &Rc<Style>, text: &Rc<Style>, out: &mut Vec<Id>) {
        for c in nodes {
            if self.elements >= self.most {
                break;
            }
            match self.doc.data(c) {
                NodeData::Text(_) => {
                    let id = self.text(Some(c), text, self.doc.text(c).unwrap());
                    out.push(id);
                }
                NodeData::Element { .. } => self.child(c, Some(style), out),
                _ => {}
            }
        }
    }

    /// `<details>`: its `<summary>`, or a label in its place, and one box with everything else, which `content-visibility` hides.
    fn folding(&mut self, n: NodeId, style: &Rc<Style>, out: &mut Vec<Id>) {
        let doc = self.doc;
        if let Some(s) = doc.summary(n) {
            self.child(s, Some(style), out);
        } else {
            let kind = if doc.attr(n, "open").is_some() { ListStyle::Open } else { ListStyle::Closed };
            let label = Rc::new(Style { list_style_type: kind, list_inside: true, content: Some([].into()), ..Style::anonymous(style, Display::ListItem) });
            let (marker, text, first) = (self.marker(n, &label, Pseudo::BeforeMarker), self.text(None, &label, "Details"), out.len());
            self.container(None, self.placed(&label), vec![text], out);
            self.mark(out[first], marker, &label);
        }
        let Some(inner) = self.cascade.pseudo(doc, n, Pseudo::DetailsContent, style, self.state).filter(|s| s.display != Display::None) else { return };
        let inner = self.placed(&inner);
        let mut kids = Vec::new();
        if !inner.rare.contain.skip {
            let item = self.item;
            self.item = if inner.display == Display::Contents { item } else { lays_items(&inner) };
            self.flow(doc.children(n).filter(|&c| doc.folder(c) == Some(n)), style, &inner, &mut kids);
            self.item = item;
        }
        if inner.display == Display::Contents { out.extend(kids) } else { self.container(None, inner, kids, out) }
    }

    /// The boxes of an element inside another one.
    fn child(&mut self, n: NodeId, parent: Option<&Rc<Style>>, out: &mut Vec<Id>) {
        if let (Some(k), Some(m)) = (&self.kept, &self.cascade.motion)
            && let Some(id) = k.get(n)
        {
            // Transitions begin from the style on the screen.
            m.borrow_mut().remember(n, &self.boxes[id].style, false);
        }
        let style = self.cascade.style(self.doc, n, parent, self.state);
        self.elements += 1;
        if let Some((old, rest)) = self.rest.as_mut().filter(|_| self.elements.is_multiple_of(BREATH)) {
            if self.behind {
                std::mem::swap(&mut old.boxes, &mut self.boxes);
            }
            rest(old);
            if self.behind {
                std::mem::swap(&mut old.boxes, &mut self.boxes);
            }
        }
        let (mark, own) = (self.touches.len(), self.elements);
        if let Some(id) = self.graft(n, &style) {
            let counts = self.counts.get(&id).cloned().unwrap_or_default();
            for (name, before, _) in counts.iter().filter(|c| c.1.is_some()) {
                self.touch(name, self.counter(name).map_or(0, |c| c.1), *before, false);
            }
            self.count(Some(n), &style);
            self.striped |= self.boxes[id].striped;
            for (name, _, after) in &counts {
                if **name == *QUOTES {
                    self.quotes = *after as usize;
                }
                self.counters.iter_mut().rfind(|c| c.name == *name).into_iter().for_each(|c| c.value = *after);
            }
            out.push(id);
        } else {
            let first = out.len();
            if self.deep < DEEPEST {
                let (columns, outer) = (style.multicol(), std::mem::take(&mut self.striped));
                let style = if columns && self.strips >= STRIPS { undivided(&style) } else { style };
                self.deep += 1;
                self.strips += columns as usize;
                self.element(n, style, out);
                self.strips -= columns as usize;
                self.deep -= 1;
                self.striped |= columns;
                out[first..].iter().for_each(|&id| self.boxes[id].striped = self.striped);
                self.striped |= outer;
            } else {
                self.boxless.insert(n);
            }
            if let [id] = out[first..]
                && self.boxes[id].node == Some(n)
            {
                self.tally(id, mark, own);
            }
        }
        // Those that were started in here are nothing to the elements around.
        let mut kept = mark;
        for i in mark..self.touches.len() {
            if self.touches[i].by >= own {
                continue;
            }
            let (name, by, before) = (self.touches[i].name.clone(), self.touches[i].by, self.touches[i].before);
            match self.touches[mark..kept].iter_mut().find(|k| k.name == name) {
                // The farthest one decides how far out this still matters.
                Some(k) => (k.by, k.before) = (k.by.min(by), before.and(k.before)),
                None => {
                    self.touches[i].own = false;
                    self.touches.swap(i, kept);
                    kept += 1;
                }
            }
        }
        self.touches.truncate(kept);
    }

    /// Notes down what the box of an element, begun as the one with the number `own`, has to do with counters.
    fn tally(&mut self, id: Id, mark: usize, own: usize) {
        let started = self.counters.iter().filter(|c| c.by == own && c.level == self.level).map(|c| (c.name.clone(), None, c.value));
        let mut out: Vec<Tally> = started.collect();
        let outer = || self.touches[mark..].iter().filter(|t| t.by < own);
        self.boxes[id].alone = outer().all(|t| t.own);
        if !self.boxes[id].alone && outer().all(|t| t.before.is_some()) {
            for t in outer() {
                if !out.iter().any(|o| o.0 == t.name && o.1.is_some()) {
                    out.push((t.name.clone(), t.before, self.counter(&t.name).map_or(0, |c| c.0)));
                }
            }
        }
        if !out.is_empty() {
            self.counts.insert(id, out);
        }
    }

    fn touch(&mut self, name: &Rc<str>, by: usize, before: Option<i32>, own: bool) {
        self.touches.push(Touch { name: name.clone(), by, before, own });
    }

    /// The value of the innermost counter with this name, the element that has started it, and whether it can also be changed here.
    fn counter(&self, name: &str) -> Option<(i32, usize, bool)> {
        if name == QUOTES {
            return Some((self.quotes as i32, 0, true));
        }
        let at = self.counters.iter().rposition(|c| *c.name == *name)?;
        Some((self.counters[at].value, self.counters[at].by, at >= self.fence))
    }

    /// The value of the innermost counter with this name. It is noted down that somebody wanted to know.
    fn read(&mut self, name: &Rc<str>) -> i32 {
        let (value, by, open) = self.counter(name).unwrap_or((0, 0, false));
        self.touch(name, by, Some(value).filter(|_| open), false);
        value
    }

    /// Whether the box depends on no counter from outside, or finds them all as it did before.
    fn counts_same(&self, id: Id) -> bool {
        let known = || self.counts.get(&id).into_iter().flatten().filter_map(|c| Some((&c.0, c.1?)));
        self.boxes[id].alone || known().next().is_some() && known().all(|(name, before)| self.counter(name).is_some_and(|c| (c.0, c.2) == (before, true)))
    }

    /// The old box of an element that comes out the same as before.
    fn graft(&self, n: NodeId, style: &Rc<Style>) -> Option<Id> {
        let k = self.kept.as_ref().filter(|k| self.grafts && !k.open.contains(&n))?;
        let id = k.get(n)?;
        let b = &self.boxes[id];
        // Text next to lines, parts of tables and what the layout itself changes are cheap to build again.
        let whole = matches!(b.kind, Kind::Block | Kind::Lines | Kind::Flex | Kind::Grid | Kind::Table | Kind::Replaced | Kind::Cell { .. }) && matches!(b.widget, Widget::None | Widget::Button | Widget::Fieldset | Widget::Legend);
        if !whole || !self.counts_same(id) || b.opened || b.captioned || b.item != self.item || b.striped && self.strips > 0 || style.display == Display::None {
            return None;
        }
        let style = self.fitted(n, style.clone());
        let style = self.placed(&style);
        (Rc::ptr_eq(&style, &b.style) || style == b.style).then_some(id)
    }

    /// The style of an element with the kind of box that its place requires.
    fn fitted(&self, n: NodeId, style: Rc<Style>) -> Rc<Style> {
        if style.display != Display::Inline {
            return style;
        }
        if self.item {
            return with_display(&style, Display::Block);
        }
        // Kontrolka jest zawsze osobnym pudełkiem, choćby autor chciał ją wpleść w wiersz.
        let block = |t| matches!(t, "button" | "fieldset" | "textarea" | "input" | "select" | "meter" | "progress");
        if self.doc.ns(n) == Some(Ns::Html) && self.doc.tag(n).is_some_and(block) { with_display(&style, Display::InlineBlock) } else { style }
    }

    /// The track and the handle of a slider whose page styles them. Otherwise the browser draws them itself.
    fn slider(&mut self, n: NodeId, own: &Rc<Style>, out: &mut Vec<Id>) -> bool {
        if self.doc.control(n) != Some(Control::Range) || own.writing_mode.vertical() {
            return false;
        }
        let Some(thumb) = self.cascade.pseudo(self.doc, n, Pseudo::SliderThumb, own, self.state) else { return false };
        let track = self.cascade.pseudo(self.doc, n, Pseudo::SliderTrack, own, self.state);
        // A slider that looks native keeps the usual handle too.
        let usual = thumb.native || own.native;
        if usual && track.is_none() {
            return false;
        }
        let part = |s: &Style| Style { display: Display::Block, ..s.clone() };
        let mut knob = part(&thumb);
        if usual {
            // The usual handle on a track that the page has styled.
            let side = Size::Len(Len::px(16.0 * own.rare.zoomed));
            knob = Style { width: side.clone(), height: side, margin_top: thumb.margin_top.clone(), bg_color: Paint::Color(accent(own)), ..Style::anonymous(own, Display::Block) };
            let half = || (Len::pct(0.5), Len::pct(0.5));
            (knob.radius_tl, knob.radius_tr, knob.radius_br, knob.radius_bl) = (half(), half(), half(), half());
        }
        // The handle moves along the track without its own width.
        let wide = if let Size::Len(l) = &knob.width { l.resolve(0.0) } else { 0.0 };
        let at = self.doc.range(n).part() as f32;
        let shift = Size::Len(Len::Linear { px: -at * wide, pct: at });
        knob.position = Position::Relative;
        if own.rtl { knob.right = shift } else { knob.left = shift }
        let mut lane = track.map_or_else(|| Style::anonymous(own, Display::Block), |t| part(&t));
        (lane.flex_grow, lane.min_width, lane.border_box, lane.align_self) = (1.0, Size::Len(Len::ZERO), true, Align::Center);
        // An empty `content` tells a generated box from an anonymous one.
        lane.content = Some([].into());
        let full = || Size::Len(Len::pct(1.0));
        let row = Style { width: full(), height: full(), ..Style::anonymous(own, Display::Flex) };
        let knob = self.push(None, Rc::new(knob), Kind::Block, vec![]);
        let lane = self.push(None, Rc::new(lane), Kind::Block, vec![knob]);
        self.container(None, Rc::new(row), vec![lane], out);
        true
    }

    /// Tekst widoczny w polu formularza i czy to podpowiedź. `None` dla zwykłych elementów.
    fn control_text(&self, n: NodeId) -> Option<(String, bool)> {
        let d = self.doc;
        let kind = d.control(n).filter(|_| !d.is_html(n, "button"))?;
        let or = |default: &str| d.attr(n, "value").unwrap_or(default).to_owned();
        let mut text = match kind {
            Control::Submit => or("Submit"),
            Control::Reset => or("Reset"),
            Control::Button => or(""),
            Control::File => match d.files(n) {
                [] => "No file chosen".into(),
                [one] => one.name.clone(),
                many => format!("{} files", many.len()),
            },
            Control::Select if d.is_listbox(n) => return None,
            Control::Select => d.selected(n).map(|o| d.label(o)).unwrap_or_default(),
            Control::Check | Control::Radio | Control::Range | Control::Color | Control::Image | Control::Hidden => return Some((String::new(), false)),
            Control::Password => "•".repeat(d.value(n).chars().count()),
            Control::Text | Control::TextArea => d.value(n).into_owned(),
        };
        let hint = d.is_editable(n) && text.is_empty();
        if hint {
            text = d.attr(n, "placeholder").or_else(|| d.date_pattern(n)).unwrap_or_default().to_owned();
        }
        // Znak zerowej szerokości daje pustemu polu i pustemu ostatniemu wierszowi linię bazową i miejsce na kursor.
        if text.is_empty() || text.ends_with('\n') {
            text.push('\u{200B}');
        }
        Some((text, hint))
    }

    fn image(&mut self, node: Option<NodeId>, mut style: Rc<Style>, natural: Option<Natural>) -> Id {
        // An image can't be a part of a table.
        if matches!(style.display, Display::RowGroup | Display::HeaderGroup | Display::FooterGroup | Display::Row | Display::Cell | Display::Column | Display::ColumnGroup | Display::Caption) {
            style = Rc::new(Style { display: Display::Inline, ..(*style).clone() });
        }
        let id = self.push(node, style, Kind::Replaced, vec![]);
        let natural = natural.unwrap_or(Natural::fixed(0.0, 0.0));
        let natural = natural.by(self.boxes[id].style.rare.zoomed);
        let view = natural.w.zip(natural.h).and_then(|size| self.boxes[id].style.view_box(size));
        self.boxes[id].natural = Some(view.map_or(natural, |v| Natural::fixed(v[2], v[3])));
        id
    }

    fn pseudo(&mut self, n: NodeId, which: Pseudo, own: &Rc<Style>, out: &mut Vec<Id>) {
        let Some(style) = self.cascade.pseudo(self.doc, n, which, own, self.state) else { return };
        let Some(content) = style.content.clone().filter(|c| style.display != Display::None && **c != [Content::None]) else { return };
        self.count(None, &style);
        let marker = if style.is_item() { self.marker(n, &style, if which == Pseudo::Before { Pseudo::BeforeMarker } else { Pseudo::AfterMarker }) } else { None };
        let mut children = Vec::new();
        for m in self.generated(n, &style, &content) {
            children.push(match m {
                Mark::Image(u, _) => {
                    let own = Style { content: Some([Content::Url(u.clone())].into()), ..Style::anonymous(&style, Display::Inline) };
                    self.image(None, Rc::new(own), (self.natural)(n, Some(&u)))
                }
                Mark::Text(t) => self.text(None, &style, &t),
                Mark::Symbol(_) | Mark::Gradient(_) => continue,
            });
        }
        let first = out.len();
        self.container(None, self.placed(&style), children, out);
        if let (Some(m), Some(&id)) = (marker, out.get(first)) {
            self.mark(id, Some(m), &style);
        }
    }

    /// Wartość `content`: teksty z policzonymi licznikami i cudzysłowami oraz obrazy między nimi.
    fn generated(&mut self, n: NodeId, style: &Style, content: &[Content]) -> Vec<Mark> {
        let mut text = String::new();
        let mut out = Vec::new();
        for c in content.iter() {
            if matches!(c, Content::OpenQuote | Content::CloseQuote | Content::SkipQuote { .. }) {
                self.touch(&self.names.1.clone(), 0, Some(self.quotes as i32), false);
            }
            match c {
                Content::Text(t) => text += t,
                Content::Attr(a) => text += self.doc.attr(n, a).unwrap_or_default(),
                Content::OpenQuote => {
                    text += &self.quote(n, style, true);
                    self.quotes += 1;
                }
                Content::CloseQuote if self.quotes > 0 => {
                    self.quotes -= 1;
                    text += &self.quote(n, style, false);
                }
                Content::CloseQuote => {}
                Content::SkipQuote { open } => self.quotes = if *open { self.quotes + 1 } else { self.quotes.saturating_sub(1) },
                Content::Counter(name, separator, kind) => {
                    // `counters()` shows all the ones with that name, so also those started far above.
                    if separator.is_some() {
                        self.touch(name, 0, None, false);
                    } else {
                        self.read(name);
                    }
                    let write = |n| self.cascade.counters.write(kind, n, false);
                    let mut values = self.counters.iter().filter(|c| c.name == *name).map(|c| write(c.value)).collect::<Vec<_>>();
                    if values.is_empty() {
                        values.push(write(0));
                    }
                    text += &separator.as_ref().map_or_else(|| values.last().cloned().unwrap(), |s| values.join(s));
                }
                Content::Url(u) => {
                    if !text.is_empty() {
                        out.push(Mark::Text(std::mem::take(&mut text).into()));
                    }
                    out.push(Mark::Image(u.clone(), (0.0, 0.0)));
                }
                Content::None => {}
            }
        }
        if !text.is_empty() {
            out.push(Mark::Text(text.into()));
        }
        out
    }

    fn element(&mut self, n: NodeId, style: Rc<Style>, out: &mut Vec<Id>) {
        let d = self.doc;
        // Without a box there is nothing left of a picture or a control, so for them `contents` means `none`.
        let hollow = |t| matches!(t, "br" | "wbr" | "meter" | "progress" | "canvas" | "embed" | "object" | "audio" | "iframe" | "img" | "video" | "input" | "textarea" | "select");
        let hollow = || if d.ns(n) == Some(Ns::Html) { d.tag(n).is_some_and(hollow) } else { d.ns(n) == Some(Ns::Svg) };
        if style.display == Display::None || style.display == Display::Contents && hollow() {
            return;
        }
        let style = self.fitted(n, style);
        if style.display != Display::Contents {
            self.count(Some(n), &style);
        }
        if d.is_html(n, "br") {
            out.push(self.push(Some(n), style, Kind::Break, vec![]));
            return;
        }
        let tag = if d.ns(n) == Some(Ns::Html) { d.tag(n).unwrap() } else { "" };
        let svg = d.ns(n) == Some(Ns::Svg);
        // Obraz z `content` zastępuje treść każdego elementu.
        if let (Some([Content::Url(u)]), false) = (style.content.clone().as_deref(), svg) {
            out.push(self.image(Some(n), style, (self.natural)(n, Some(u))));
            return;
        }
        // `<object>`, którego nie umiemy pokazać, ma w środku treść zastępczą.
        let natural = if tag == "object" { (self.natural)(n, None) } else { None };
        if svg || matches!(tag, "img" | "video" | "audio" | "canvas" | "iframe" | "embed") || natural.is_some() || d.control(n) == Some(Control::Image) {
            let natural = natural.or_else(|| if tag == "canvas" { None } else { (self.natural)(n, None) });
            let alt = d.attr(n, "alt").unwrap_or_default();
            if tag == "img" && natural.is_none() && !alt.is_empty() && matches!(style.width, Size::Auto) {
                // Brak obrazu: pokazujemy tekst zastępczy.
                let t = self.text(Some(n), &style, alt);
                out.push(self.push(Some(n), with_display(&style, Display::Inline), Kind::Inline, vec![t]));
                return;
            }
            let natural = natural.or(match tag {
                "img" | "input" => None,
                "canvas" => {
                    let side = |a, or| d.attr(n, a).and_then(|v| v.trim().parse::<u32>().ok()).map_or(or, |v| v as f32);
                    Some(Natural::fixed(side("width", 300.0), side("height", 150.0)))
                }
                "video" => Some(Natural::fixed(300.0, 150.0)),
                // Ramka ma domyślny rozmiar, ale nie ma proporcji.
                _ => Some(Natural { w: Some(300.0), h: Some(150.0), ratio: None }),
            });
            out.push(self.image(Some(n), style, natural));
            return;
        }
        if style.display == Display::Contents {
            self.boxless.insert(n);
            let children = self.children_of(n, &style);
            out.extend(children);
            return;
        }
        let marker = if style.is_item() { self.marker(n, &style, Pseudo::Marker) } else { None };
        let inline = matches!(style.display, Display::Inline | Display::Ruby | Display::RubyText);
        let mut children = if style.rare.contain.skip && !inline { Vec::new() } else { self.children_of(n, &style) };
        if !matches!(style.display, Display::Inline | Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid | Display::GridLanes | Display::InlineGridLanes | Display::Table | Display::InlineTable) {
            self.first_letter(n, &mut children);
        }
        if (self.state.full == Some(n) || ["data-rf-modal", "data-rf-popover-open"].iter().any(|a| d.attr(n, a).is_some()))
            && let Some(back) = self.cascade.pseudo(d, n, Pseudo::Backdrop, &style, self.state).filter(|s| s.display != Display::None)
        {
            // Zasłona leży tuż pod oknem, na tym samym poziomie.
            let id = self.push(None, back, Kind::Block, vec![]);
            out.push(id);
        }
        let first = out.len();
        self.container(Some(n), self.placed(&style), children, out);
        let Some(&id) = out.get(first) else { return };
        self.mark(id, marker, &style);
        self.boxes[id].widget = self.widget(n, tag);
        if self.cascade.pseudo(d, n, Pseudo::FirstLine, &style, self.state).is_some() {
            self.lead(id, n);
        }
    }

    /// Daje znacznik gotowemu pudełku punktu listy.
    fn mark(&mut self, id: Id, marker: Option<Marker>, style: &Rc<Style>) {
        match marker {
            // Punkt w środku wiersza nie ma miejsca obok siebie.
            Some(m) if style.list_inside || style.display == Display::Inline => {
                let t = self.marker_box(m, style);
                self.markers.push(t);
                match self.boxes[id].kind {
                    Kind::Lines | Kind::Inline => self.boxes[id].children.insert(0, t),
                    _ => {
                        let line = self.anonymous(style, Display::Block, Kind::Lines, vec![t]);
                        self.boxes[id].children.insert(0, line);
                    }
                }
            }
            m => self.boxes[id].marker = m.map(std::boxed::Box::new),
        }
    }

    /// Style pierwszego wiersza bloku `id` elementu `n`, który ma `::first-line`. Wiersz może leżeć w bloku głębiej,
    /// a wtedy działają na niego też style przodków, od zewnętrznego.
    fn lead(&mut self, mut id: Id, n: NodeId) {
        let mut path = vec![n];
        while self.boxes[id].kind == Kind::Block {
            let first = |t: &Tree| t.boxes[id].children.iter().copied().find(|&c| t.in_flow_block(c));
            let Some(c) = self.view(first) else { return };
            path.extend(self.boxes[c].node.filter(|_| !self.boxes[c].opened));
            id = c;
        }
        let field = path.last().is_some_and(|&n| self.doc.control(n).is_some() && self.boxes[id].widget != Widget::Button);
        if self.boxes[id].kind != Kind::Lines || field {
            return;
        }
        let own = self.boxes[id].style.clone();
        let (mut lead, mut plain) = (own.clone(), Style { bg_color: Style::default().bg_color, decoration_line: 0, ..(*own).clone() });
        Rc::make_mut(&mut plain.rare).bg_image = None;
        for &n in &path {
            if let Some(s) = self.cascade.pseudo(self.doc, n, Pseudo::FirstLine, &lead, self.state) {
                plain.dress(&s);
                lead = s;
            }
        }
        let mut list = vec![(id, Rc::new(plain.led(&lead)))];
        self.lead_inside(id, (*path.last().unwrap(), &own), &Rc::new(own.led(&lead)), &mut list);
        self.leads.insert(id, list);
    }

    /// Style tego, co leży w pudełku `id` w pierwszym wierszu. `from` to najbliższy element i jego zwykły styl.
    fn lead_inside(&mut self, id: Id, from: (NodeId, &Rc<Style>), lead: &Rc<Style>, list: &mut Vec<(Id, Rc<Style>)>) {
        for c in self.boxes[id].children.clone() {
            let b = &self.boxes[c];
            let (own, node) = (b.style.clone(), b.node);
            // Elementy z `display: contents` nie mają pudełek, ale ich style się dziedziczą.
            let between: Vec<NodeId> = node.map_or(vec![], |n| self.doc.flat_ancestors(n).take_while(|&p| p != from.0).collect());
            let mut inherited = lead.clone();
            for &p in between.iter().rev() {
                let s = self.cascade.style(self.doc, p, Some(&inherited), self.state);
                if s.display != Display::Contents {
                    break;
                }
                inherited = s;
            }
            let lead = &inherited;
            let (style, from) = match (&b.kind, node) {
                (Kind::Text(_), _) => (lead.clone(), from),
                (Kind::Inline | Kind::Break, Some(n)) => {
                    let new = self.cascade.style(self.doc, n, Some(lead), self.state);
                    let whole = self.cascade.style(self.doc, n, Some(from.1), self.state);
                    // Część elementu rozciętego blokiem ma własne krawędzie.
                    let part = |s: &Style| Style {
                        display: own.display, position: own.position, margin_left: own.margin_left.clone(), margin_right: own.margin_right.clone(),
                        padding_left: own.padding_left.clone(), padding_right: own.padding_right.clone(), border_left_width: own.border_left_width, border_right_width: own.border_right_width,
                        ..s.clone()
                    };
                    (if Rc::ptr_eq(&own, &whole) { new } else { Rc::new(part(&new)) }, (n, &own))
                }
                (Kind::Inline, None) => {
                    // Pudełko nie pamięta, z którego pseudoelementu powstało, ale poznamy je po stylu.
                    let mut found = own.clone();
                    for which in [Pseudo::Before, Pseudo::After, Pseudo::FirstLetter] {
                        if self.cascade.pseudo(self.doc, from.0, which, from.1, self.state).is_some_and(|s| s == own) {
                            found = self.cascade.pseudo(self.doc, from.0, which, lead, self.state).unwrap();
                            break;
                        }
                    }
                    (found, from)
                }
                _ => continue,
            };
            list.push((c, style.clone()));
            self.lead_inside(c, from, &style, list);
        }
    }

    fn widget(&self, n: NodeId, tag: &str) -> Widget {
        let d = self.doc;
        let num = |a: &str| d.attr(n, a).and_then(|v| v.trim().parse::<f32>().ok()).filter(|v| v.is_finite());
        let count = |a: &str, default: f32| num(a).map(f32::trunc).filter(|v| *v > 0.0).unwrap_or(default);
        // Położenie wartości w przedziale. Pusty przedział zostaje przy początku.
        let part = |v: f32, (a, b): (f32, f32)| if b > a { ((v - a) / (b - a)).clamp(0.0, 1.0) } else { 0.0 };
        let Some(kind) = d.control(n) else {
            return match tag {
                "progress" => {
                    let max = num("max").filter(|m| *m > 0.0).unwrap_or(1.0);
                    Widget::Bar { at: d.attr(n, "value").map(|_| part(num("value").unwrap_or(0.0), (0.0, max))), color: ACCENT }
                }
                "meter" => {
                    let min = num("min").unwrap_or(0.0);
                    let max = num("max").unwrap_or(1.0).max(min);
                    let within = |v: Option<f32>, default: f32, least: f32| v.unwrap_or(default).clamp(least, max);
                    let value = within(num("value"), 0.0, min);
                    let low = within(num("low"), min, min);
                    let high = within(num("high"), max, low);
                    let best = within(num("optimum"), (min + max) / 2.0, min);
                    // Ocena zależy od tego, o ile progów wartość leży od najlepszego przedziału.
                    let zone = |v: f32| if v < low { 0i32 } else if v > high { 2 } else { 1 };
                    let color = match (zone(value) - zone(best)).abs() {
                        0 => Color::rgb(0x10, 0x7C, 0x10),
                        1 => Color::rgb(0xFF, 0xB9, 0x00),
                        _ => Color::rgb(0xD8, 0x3B, 0x01),
                    };
                    Widget::Bar { at: Some(part(value, (min, max))), color }
                }
                "fieldset" => Widget::Fieldset,
                "legend" => Widget::Legend,
                _ => Widget::None,
            };
        };
        match kind {
            Control::Text if d.date_pattern(n).is_some() => Widget::Field { size: 0.0 },
            Control::Text | Control::Password => Widget::Field { size: count("size", 20.0) },
            Control::TextArea => Widget::Area { cols: count("cols", 20.0), rows: count("rows", 2.0) },
            Control::File => Widget::File,
            Control::Check | Control::Radio => Widget::Check { round: kind == Control::Radio, on: d.is_checked(n), off: d.is_disabled(n) },
            Control::Select if d.is_listbox(n) => Widget::List { rows: count("size", 4.0) },
            Control::Select => Widget::Select,
            Control::Range => {
                Widget::Range { at: d.range(n).part() as f32, off: d.is_disabled(n) }
            }
            Control::Color => Widget::Color(hex(d.value(n).trim()).unwrap_or(Color::BLACK)),
            Control::Submit | Control::Reset | Control::Button => Widget::Button,
            _ => Widget::None,
        }
    }

    /// Wykonuje `counter-reset`, `counter-increment` i `counter-set` elementu albo pseudoelementu.
    fn count(&mut self, n: Option<NodeId>, s: &Style) {
        let d = self.doc;
        let number = |a: &str| n.and_then(|n| d.attr(n, a)).and_then(|v| v.trim().parse::<i32>().ok());
        let reset = |b: &mut Self, name: &Rc<str>, value: i32| {
            let (level, by) = (b.level, b.elements);
            match b.counters.iter_mut().find(|c| c.name == *name && c.level == level) {
                Some(c) => (c.value, c.by) = (value, by),
                None => b.counters.push(Counter { name: name.clone(), level, value, by }),
            }
        };
        let change = |b: &mut Self, name: &Rc<str>, f: &dyn Fn(i32) -> i32| {
            let found = b.counters.iter_mut().skip(b.fence).rfind(|c| c.name == *name);
            let (by, before) = found.as_ref().map_or((0, None), |c| (c.by, Some(c.value)));
            match found {
                Some(c) => c.value = f(c.value),
                None => {
                    reset(b, name, f(0));
                    // It came to be only because nobody before had such a counter.
                    b.counters.last_mut().into_iter().for_each(|c| c.by = 0);
                }
            }
            b.touch(name, by, before, n.is_some());
        };
        // Numeracja list to zwykły licznik `list-item`, który ustawia przeglądarka.
        let item = self.names.0.clone();
        let tag = n.filter(|&n| d.ns(n) == Some(Ns::Html)).and_then(|n| d.tag(n)).unwrap_or_default();
        let reversed = |list: NodeId| d.is_html(list, "ol") && d.attr(list, "reversed").is_some();
        if matches!(tag, "ol" | "ul" | "menu" | "dir") {
            let list = n.unwrap();
            let start = if reversed(list) {
                number("start").unwrap_or_else(|| d.children(list).filter(|&c| d.is_html(c, "li")).count() as i32) + 1
            } else {
                number("start").unwrap_or(1) - 1
            };
            reset(self, &item, start);
        }
        let own = |l: &rf_css::style::List<(Rc<str>, i32)>| l.iter().flat_map(|l| l.iter()).any(|c| c.0 == item);
        s.counter_reset.iter().flat_map(|l| l.iter()).for_each(|(name, v)| reset(self, name, *v));
        if s.is_item() && !own(&s.counter_increment) {
            let step = if n.and_then(|n| d.parent(n)).is_some_and(reversed) { -1 } else { 1 };
            change(self, &item, &|v| v + step);
        }
        s.counter_increment.iter().flat_map(|l| l.iter()).for_each(|(name, by)| change(self, name, &|v| v.checked_add(*by).unwrap_or(v)));
        if let (true, Some(v)) = (tag == "li", number("value")) {
            change(self, &item, &|_| v);
        }
        s.counter_set.iter().flat_map(|l| l.iter()).for_each(|(name, to)| change(self, name, &|_| *to));
    }

    fn quote(&self, n: NodeId, s: &Style, open: bool) -> Rc<str> {
        let pick = |a: &Rc<str>, b: &Rc<str>| if open { a.clone() } else { b.clone() };
        if let Some(list) = &s.quotes {
            return list.get(self.quotes.min(list.len().saturating_sub(1))).map_or("".into(), |(a, b)| pick(a, b));
        }
        // Liczy się język otoczenia cytatu, a nie jego samego.
        let lang = self.doc.flat_ancestors(n).find_map(|n| self.doc.attr(n, "lang")).unwrap_or_default();
        pairs(lang)[if self.quotes == 0 { 0 } else { 2 } + if open { 0 } else { 1 }].to_string().into()
    }

    fn marker(&mut self, n: NodeId, own: &Rc<Style>, which: Pseudo) -> Option<Marker> {
        let ruled = self.cascade.pseudo(self.doc, n, which, own, self.state);
        let style = ruled.clone().unwrap_or_else(|| own.clone());
        let image = |b: &Self, u: &Rc<str>| (b.natural)(n, Some(u)).map(|p| Mark::Image(u.clone(), p.by(own.rare.zoomed).within((own.font_size, own.font_size))));
        let kind = own.list_style_type;
        let mark = if let Some(content) = style.content.clone().filter(|_| ruled.is_some()) {
            if *content == [Content::None] {
                return None;
            }
            let parts = self.generated(n, &style, &content);
            match &parts[..] {
                [Mark::Image(u, _)] => {
                    let mark = image(self, u)?;
                    // Only an image from `list-style-image` keeps a distance from the text.
                    return Some(Marker { style, mark, shift: 0.0, tight: true });
                }
                parts => Mark::Text(parts.iter().filter_map(|p| if let Mark::Text(t) = p { Some(&**t) } else { None }).collect::<String>().into()),
            }
        } else if let Some(m) = if let Image::Url(u) = &own.rare.list_image { image(self, &(&**u).into()) } else { None } {
            m
        } else if let Image::Gradient(g) = &own.rare.list_image {
            Mark::Gradient(g.clone())
        } else if let Some(Numbering::Text(t)) = &own.rare.numbering {
            Mark::Text(t.clone())
        } else if is_symbol(kind) {
            Mark::Symbol(kind)
        } else if kind == ListStyle::None {
            return None;
        } else {
            // Its place in the list matters, but nothing outside the list does.
            let value = self.read(&self.names.0.clone());
            Mark::Text(own.rare.numbering.as_ref().map_or_else(|| format!("{value}. "), |k| self.cascade.counters.write(k, value, true)).into())
        };
        let style = match (&mark, ruled) {
            (_, Some(s)) => s,
            (Mark::Text(_), None) => {
                // Items of a list usually share their style, so their markers do too.
                let pair = match self.numbers.take() {
                    Some(p) if Rc::ptr_eq(&p.0, own) => p,
                    last => (own.clone(), Rc::new(own.marker(last.as_ref().map(|p| (&*p.0, &*p.1))))),
                };
                self.numbers.insert(pair).1.clone()
            }
            (_, None) => style,
        };
        if style.text_transform == TextTransform::NONE {
            return Some(Marker { style, mark, shift: 0.0, tight: false });
        }
        // Znacznik bez własnych reguł nie zmienia wielkości liter razem z treścią.
        let mark = match mark {
            Mark::Text(t) if !Rc::ptr_eq(&style, own) => {
                let mut t = t.to_string();
                crate::letters::change(&mut t, 0, style.text_transform, style.locale.as_deref());
                Mark::Text(t.into())
            }
            m => m,
        };
        let style = Rc::new(Style { text_transform: TextTransform::NONE, ..(*style).clone() });
        Some(Marker { style, mark, shift: 0.0, tight: false })
    }

    /// Znacznik stojący w treści, przed pierwszym słowem.
    fn marker_box(&mut self, m: Marker, own: &Rc<Style>) -> Id {
        let gap = |px: f32| {
            let (mut s, gap) = (Style::anonymous(&m.style, Display::Inline), Size::Len(Len::px(px)));
            if s.rtl { s.margin_left = gap } else { s.margin_right = gap }
            s
        };
        let (em, near) = (m.style.font_size, m.gap());
        match m.mark {
            Mark::Text(t) => {
                let text = self.text(None, &m.style, &t);
                let mut style = Style::anonymous(&m.style, Display::Inline);
                // Znacznik nie miesza się z treścią, gdy obie mają różne kierunki pisma.
                if bidi::needed(&t) || style.rtl {
                    Rc::make_mut(&mut style.rare).unicode_bidi = m.style.rare.unicode_bidi;
                }
                self.push(None, Rc::new(style), Kind::Inline, vec![text])
            }
            Mark::Image(u, (w, h)) => {
                let style = Style { content: Some([Content::Url(u)].into()), ..gap(near) };
                let id = self.push(None, Rc::new(style), Kind::Replaced, vec![]);
                self.boxes[id].natural = Some(Natural::fixed(w, h));
                id
            }
            Mark::Gradient(g) => {
                let side = Size::Len(Len::px(own.font_size));
                let mut style = Style { display: Display::InlineBlock, width: side.clone(), height: side, ..gap(7.0) };
                Rc::make_mut(&mut style.rare).bg_image = Some([Image::Gradient(g)].into());
                self.push(None, Rc::new(style), Kind::Block, vec![])
            }
            Mark::Symbol(k) => {
                let style = gap(if matches!(k, ListStyle::Open | ListStyle::Closed) { 0.4 * em } else { em + 1.0 });
                let id = self.push(None, Rc::new(style), Kind::Replaced, vec![]);
                self.boxes[id].widget = Widget::Symbol(k);
                // The symbol stands for a letter, so its line is as high as the marker's.
                self.push(None, Rc::new(Style::anonymous(&m.style, Display::Inline)), Kind::Inline, vec![id])
            }
        }
    }

    /// Wydziela `::first-letter` z pierwszego tekstu bloku razem z sąsiednią interpunkcją.
    fn first_letter(&mut self, n: NodeId, children: &mut Vec<Id>) {
        let mut probe = self.cascade.pseudo(self.doc, n, Pseudo::FirstLetter, &children.first().map_or_else(Rc::default, |&c| self.boxes[c].style.clone()), self.state);
        if probe.take().is_none() {
            return;
        }
        // Ścieżka do tekstu: przez elementy śródliniowe i bloki, z pominięciem wyjętych z przepływu.
        fn find(t: &Tree, markers: &[Id], list: &[Id], path: &mut Vec<usize>) -> Option<bool> {
            for (i, &c) in list.iter().enumerate() {
                if markers.contains(&c) || t.is_out_of_flow(c) || t.is_float(c) || t.is_blank_text(c) {
                    continue;
                }
                path.push(i);
                match &t.boxes[c].kind {
                    Kind::Text(_) => return Some(true),
                    Kind::Inline | Kind::Block | Kind::Lines if !matches!(t.boxes[c].style.display, Display::InlineBlock) => match find(t, markers, &t.boxes[c].children, path) {
                        Some(r) => return Some(r),
                        // What stands behind an empty block isn't in the first line.
                        None if t.boxes[c].kind != Kind::Inline && t.boxes[c].node.is_some() => return Some(false),
                        None => path.pop(),
                    },
                    _ => return Some(false),
                };
            }
            None
        }
        let mut path = Vec::new();
        let markers = std::mem::take(&mut self.markers);
        let found = self.view(|t| find(t, &markers, children, &mut path));
        self.markers = markers;
        if found != Some(true) {
            return;
        }
        let last = path.pop().unwrap();
        let owner = path.iter().fold(None, |at: Option<Id>, &i| Some(at.map_or_else(|| children[i], |a| self.boxes[a].children[i])));
        let list = owner.map_or_else(|| children.clone(), |o| self.boxes[o].children.clone());
        let id = list[last];
        let Kind::Text(text) = self.boxes[id].kind.clone() else { return };
        let (parent, node) = (self.boxes[id].style.clone(), self.boxes[id].node);
        let dutch = parent.locale.as_deref().is_some_and(|l| l.split('-').next().is_some_and(|l| l.eq_ignore_ascii_case("nl")));
        // A line break which isn't collapsed leaves the first line empty.
        let empty = !matches!(parent.white_space, WhiteSpace::Normal | WhiteSpace::Nowrap) && text[..text.len() - text.trim_start().len()].contains('\n');
        let end = if empty { 0 } else { letter_end(&text, dutch) };
        let Some(style) = self.cascade.pseudo(self.doc, n, Pseudo::FirstLetter, &parent, self.state).filter(|_| end > 0) else { return };
        let style = self.initial_letter(style, &parent);
        let letter = self.text(node, &style, text[..end].trim_start());
        let mut new = list[..last].to_vec();
        self.container(None, style, vec![letter], &mut new);
        new.push(self.text(node, &parent, &text[end..]));
        new.extend(&list[last + 1..]);
        match owner {
            Some(o) => self.boxes[o].children = new,
            None => *children = new,
        }
    }

    /// An initial letter is a float whose capitals reach from the top of the capitals in the first line to the baseline of the last one.
    fn initial_letter(&self, style: Rc<Style>, parent: &Style) -> Rc<Style> {
        let (size, sink) = style.rare.initial_letter;
        let Some(measure) = self.cascade.measure.as_ref().filter(|_| size > 0.0 && style.float == Float::None && style.position == Position::Static) else { return style };
        let (around, own) = (measure(parent), measure(&style));
        let sink = match sink {
            Sink::Auto | Sink::Drop => size.floor(),
            Sink::Raise => 1.0,
            Sink::Lines(n) => n as f32,
        };
        let above = (size - 1.0) * around.lh;
        let lowered = (size - sink).max(0.0) * around.lh;
        let mut s = (*style).clone();
        s.font_size *= (above + around.cap) / own.cap;
        (s.display, s.float) = (Display::Block, if parent.rtl { Float::Right } else { Float::Left });
        s.rtl = parent.rtl;
        let start = if s.rtl { &mut s.margin_right } else { &mut s.margin_left };
        if let Size::Len(l) = start {
            *l = l.clone().add(s.text_indent.clone());
        }
        s.text_indent = Len::ZERO;
        Rc::make_mut(&mut s.rare).letter = [above + around.base, lowered + sink * around.lh, lowered];
        s.into()
    }

    /// The style with `display` as the place allows it: an item of a flex or grid container is a block, not a part of a table or a line.
    fn placed(&self, style: &Rc<Style>) -> Rc<Style> {
        if self.item { with_display(style, blockify(style.display)) } else { style.clone() }
    }

    /// Tworzy pudełko o rodzaju wynikającym z `display` i porządkuje jego dzieci.
    fn container(&mut self, node: Option<NodeId>, style: Rc<Style>, children: Vec<Id>, out: &mut Vec<Id>) {
        let span = |a| node.and_then(|n| self.doc.attr(n, a)).and_then(|v| v.trim().parse().ok()).unwrap_or(1usize).clamp(1, 1000);
        let kind = match style.display {
            Display::Flex | Display::InlineFlex => Kind::Flex,
            Display::Grid | Display::InlineGrid | Display::GridLanes | Display::InlineGridLanes => Kind::Grid,
            Display::Table | Display::InlineTable => Kind::Table,
            Display::RowGroup | Display::HeaderGroup | Display::FooterGroup => Kind::RowGroup,
            Display::Row => Kind::Row,
            Display::Column | Display::ColumnGroup => Kind::Column { span: span("span") },
            Display::Cell => {
                Kind::Cell { colspan: span("colspan"), rowspan: if node.and_then(|n| self.doc.attr(n, "rowspan")).is_some_and(|v| v.trim() == "0") { usize::MAX } else { span("rowspan") } }
            }
            Display::Inline | Display::Ruby => Kind::Inline,
            _ => Kind::Block,
        };
        let children = if style.display == Display::Ruby { self.ruby_pairs(&style, children) } else { children };
        let children = match kind {
            Kind::Flex | Kind::Grid => self.wrap_items(&style, children),
            Kind::Table => self.wrap_table(&style, children, &[Display::RowGroup, Display::HeaderGroup, Display::FooterGroup, Display::Caption, Display::Column, Display::ColumnGroup]),
            Kind::RowGroup => self.wrap_table(&style, children, &[Display::Row]),
            Kind::Row => self.wrap_table(&style, children, &[Display::Cell]),
            Kind::Column { .. } => children.into_iter().filter(|&c| matches!(self.boxes[c].kind, Kind::Column { .. })).collect(),
            _ => self.adopt_stray(&style, children),
        };
        let captions: Vec<Id> = if kind == Kind::Table { children.iter().copied().filter(|&c| self.boxes[c].style.display == Display::Caption).collect() } else { vec![] };
        if !captions.is_empty() {
            let rows = children.into_iter().filter(|c| !captions.contains(c)).collect();
            out.push(self.captioned_table(node, style, captions, rows));
            return;
        }
        let style = match kind {
            // Kolumna maluje tylko tło.
            Kind::Column { .. } => Rc::new(Style { outline_width: 0.0, box_shadow: None, ..(*style).clone() }),
            _ => style,
        };
        for &c in children.iter().filter(|c| self.split.contains(c)) {
            // O położeniu bloków i wierszy w środku decyduje kontener, a nie element śródliniowy.
            let lines = self.boxes[c].children.iter().copied().filter(|&l| self.boxes[l].kind == Kind::Lines && self.boxes[l].node.is_none());
            for b in lines.chain([c]).collect::<Vec<_>>() {
                let own = &self.boxes[b].style;
                if (own.rtl, own.text_align) != (style.rtl, style.text_align) {
                    let own = Rc::make_mut(&mut self.boxes[b].style);
                    (own.rtl, own.text_align) = (style.rtl, style.text_align);
                }
            }
        }
        if kind == Kind::Inline && self.view(|t| children.iter().any(|&c| t.in_flow_block(c))) {
            out.push(self.split_inline(node, &style, children));
            return;
        }
        let id = self.push(node, style.clone(), kind.clone(), children);
        match kind {
            Kind::Block => self.wrap_inline(id),
            Kind::Cell { .. } if self.has_block_child(id) => self.wrap_inline(id),
            Kind::Cell { .. } if !self.boxes[id].children.is_empty() => {
                // Komórka z samym tekstem dostaje jeden kontener wierszy.
                let kids = std::mem::take(&mut self.boxes[id].children);
                let lines = self.anonymous(&style, Display::Block, Kind::Lines, kids);
                self.boxes[id].children = vec![lines];
            }
            _ => {}
        }
        out.push(id);
    }

    /// Podpis leży poza ramką tabeli, więc obie części trafiają do wspólnego pudełka, które przejmuje jej położenie.
    fn captioned_table(&mut self, node: Option<NodeId>, style: Rc<Style>, captions: Vec<Id>, rows: Vec<Id>) -> Id {
        let auto = style.width == Size::Auto;
        let zero = Size::Len(Len::ZERO);
        let t = (*style).clone();
        let display = if t.display == Display::InlineTable { Display::InlineBlock } else { Display::FlowRoot };
        let mut outer = Style {
            position: t.position, float: t.float, clear: t.clear, z_index: t.z_index,
            align_self: t.align_self, justify_self: t.justify_self, order: t.order, flex_grow: t.flex_grow, flex_shrink: t.flex_shrink, flex_basis: t.flex_basis.clone(),
            top: t.top.clone(), right: t.right.clone(), bottom: t.bottom.clone(), left: t.left.clone(),
            margin_top: t.margin_top.clone(), margin_right: t.margin_right.clone(), margin_bottom: t.margin_bottom.clone(), margin_left: t.margin_left.clone(),
            width: if auto { Size::FitContent } else { t.width.clone() },
            opacity: t.opacity, transform: t.transform.clone(), translate: t.translate.clone(), rotate: t.rotate.clone(), scale: t.scale.clone(), transform_origin: t.transform_origin.clone(),
            // Podana szerokość nie ściska tabeli poniżej jej treści.
            min_width: Size::MinContent,
            border_box: true,
            ..Style::anonymous(&style, display)
        };
        let mut inner = Style {
            display: Display::Table, position: Position::Static, float: Float::None,
            margin_top: zero.clone(), margin_right: zero.clone(), margin_bottom: zero.clone(), margin_left: zero,
            width: if auto { Size::Auto } else { Size::Stretch },
            opacity: 1.0, transform: None, translate: None, rotate: None, scale: None,
            ..t
        };
        if inner.rare.contain.any {
            // Odcięcie obejmuje też podpisy.
            Rc::make_mut(&mut outer.rare).contain = std::mem::replace(&mut Rc::make_mut(&mut inner.rare).contain, Contain::NONE);
        }
        let table = self.push(node, Rc::new(inner), Kind::Table, rows);
        for &c in &captions {
            self.boxes[c].style = with_display(&self.boxes[c].style, Display::FlowRoot);
        }
        let (below, mut children): (Vec<Id>, Vec<Id>) = captions.into_iter().partition(|&c| self.boxes[c].style.caption_bottom);
        children.push(table);
        children.extend(below);
        let id = self.push(node, Rc::new(outer), Kind::Block, children);
        self.boxes[id].captioned = true;
        id
    }

    fn view<T>(&mut self, f: impl FnOnce(&Tree) -> T) -> T {
        let tree = Tree { boxes: std::mem::take(&mut self.boxes), ..Tree::default() };
        let r = f(&tree);
        self.boxes = tree.boxes;
        r
    }

    /// The first and the last part of an inline element that a block splits belong to the same lines as what stands next to it.
    fn join_ends(&mut self, children: Vec<Id>) -> Vec<Id> {
        let mut flat = Vec::new();
        for c in children {
            let r = &self.boxes[c].style;
            let plain = matches!(r.position, Position::Static | Position::Relative) && r.opacity == 1.0 && r.rare.filter.is_none() && r.rare.blend == Blend::Normal && !r.rare.isolate;
            if !self.boxes[c].opened || !plain {
                flat.push(c);
                continue;
            }
            let kids = self.boxes[c].children.clone();
            let line = |b: &Self, id: Option<&Id>| id.filter(|&&l| b.boxes[l].kind == Kind::Lines && b.boxes[l].node.is_none()).map_or_else(Vec::new, |&l| b.boxes[l].children.clone());
            let (before, after) = (line(self, kids.first()), line(self, kids.last().filter(|_| kids.len() > 1)));
            self.boxes[c].children = kids[!before.is_empty() as usize..kids.len() - !after.is_empty() as usize].to_vec();
            // What the container did for them they have to do for themselves now.
            let whole = self.boxes[c].style.clone();
            if whole.position == Position::Relative || whole.decoration_line != 0 {
                let node = self.boxes[c].node;
                for &p in before.iter().chain(&after) {
                    if self.boxes[p].kind != Kind::Inline || self.boxes[p].node != node {
                        continue;
                    }
                    if whole.position == Position::Relative {
                        // What is placed against the whole element stays with the whole.
                        let kids = std::mem::take(&mut self.boxes[p].children);
                        let placed = |b: &Self, k: Id| {
                            let s = &b.boxes[k].style;
                            s.position == Position::Absolute && [&s.top, &s.right, &s.bottom, &s.left].iter().any(|v| **v != Size::Auto) && b.boxes[k].node.is_some()
                        };
                        let (out, stay): (Vec<Id>, Vec<Id>) = kids.into_iter().partition(|&k| placed(self, k));
                        self.boxes[p].children = stay;
                        self.boxes[c].children.extend(out);
                    }
                    let s = Rc::make_mut(&mut self.boxes[p].style);
                    (s.position, s.z_index) = (whole.position, whole.z_index);
                    (s.decoration_line, s.decoration_color, s.decoration_style, s.decoration_thickness) = (whole.decoration_line, whole.decoration_color, whole.decoration_style, whole.decoration_thickness);
                }
            }
            flat.extend(before);
            flat.push(c);
            flat.extend(after);
        }
        flat
    }

    /// Blok wewnątrz elementu śródliniowego (`<a><div>`) dzieli go na części nad blokiem i pod nim.
    /// Wspólny kontener przejmuje to, co działa na całość, a tło i krawędzie zostają przy częściach.
    fn split_inline(&mut self, node: Option<NodeId>, style: &Rc<Style>, children: Vec<Id>) -> Id {
        let s = &**style;
        let children = self.join_ends(children);
        let mut whole = Style {
            position: s.position, z_index: s.z_index, opacity: s.opacity,
            // `justify-items` of the container concerns its own children, not blocks inside an inline element.
            justify_self: rf_css::style::Align::Normal,
            top: s.top.clone(), right: s.right.clone(), bottom: s.bottom.clone(), left: s.left.clone(),
            decoration_line: s.decoration_line, decoration_color: s.decoration_color, decoration_style: s.decoration_style, decoration_thickness: s.decoration_thickness,
            ..Style::anonymous(s, Display::Block)
        };
        let mut part = Style { position: Position::Static, z_index: None, opacity: 1.0, decoration_line: 0, ..s.clone() };
        let r = &s.rare;
        if r.filter.is_some() || r.backdrop.is_some() || r.mask_image.is_some() || r.mask_border.is_some() || r.clip_path.is_some() || r.blend != Blend::Normal || r.isolate {
            let to = Rc::make_mut(&mut whole.rare);
            (to.filter, to.blend, to.isolate) = (r.filter.clone(), r.blend, r.isolate);
            (to.backdrop, to.clip_path, to.mask_image, to.mask_border) = (r.backdrop.clone(), r.clip_path.clone(), r.mask_image.clone(), r.mask_border.clone());
            (to.mask_mode, to.mask_repeat, to.mask_position, to.mask_size) = (r.mask_mode.clone(), r.mask_repeat.clone(), r.mask_position.clone(), r.mask_size.clone());
            (to.mask_origin, to.mask_clip, to.mask_composite) = (r.mask_origin.clone(), r.mask_clip.clone(), r.mask_composite.clone());
            let from = Rc::make_mut(&mut part.rare);
            (from.filter, from.blend, from.isolate) = (None, Blend::Normal, false);
            (from.backdrop, from.clip_path, from.mask_image, from.mask_border) = (None, None, None, None);
        }
        let block: Vec<bool> = self.view(|t| children.iter().map(|&c| t.in_flow_block(c)).collect());
        let (first, last) = (block.iter().position(|b| *b).unwrap_or(0), block.iter().rposition(|b| *b).unwrap_or(0));
        let zero = || Size::Len(Len::ZERO);
        // Lewa krawędź należy do pierwszej części, a prawa do ostatniej. W piśmie od prawej jest odwrotnie.
        let cut = |start: bool, end: bool| {
            let mut p = part.clone();
            let (left, right) = if s.rtl { (end, start) } else { (start, end) };
            if !left {
                (p.margin_left, p.padding_left, p.border_left_width) = (zero(), Len::ZERO, 0.0);
            }
            if !right {
                (p.margin_right, p.padding_right, p.border_right_width) = (zero(), Len::ZERO, 0.0);
            }
            p
        };
        let edge = |p: &Style| [&p.margin_left, &p.margin_right].iter().any(|m| !matches!(m, Size::Auto) && **m != zero()) || p.padding_left != Len::ZERO || p.padding_right != Len::ZERO || p.border_left_width + p.border_right_width > 0.0;
        let mut out = Vec::new();
        let mut run = Vec::new();
        for (i, c) in children.iter().map(|c| Some(*c)).chain([None]).enumerate() {
            if let Some(c) = c
                && !block[i]
            {
                run.push(c);
                continue;
            }
            let (start, end) = (i == first, i > last);
            let style = cut(start, end);
            let blank = self.view(|t| run.iter().all(|&r| t.is_blank_text(r) || t.is_out_of_flow(r)));
            if blank && !((start || end) && edge(&style)) {
                out.append(&mut run);
            } else {
                out.push(self.push(node, Rc::new(style), Kind::Inline, std::mem::take(&mut run)));
            }
            out.extend(c);
        }
        // Kontener powstaje po częściach, bo elementowi odpowiada jego ostatnie pudełko.
        let id = self.push(node, Rc::new(whole), Kind::Block, out);
        self.split.push(id);
        self.boxes[id].opened = true;
        self.wrap_inline(id);
        id
    }

    /// Dopisek łączy się w parę z treścią, która stoi przed nim.
    fn ruby_pairs(&mut self, style: &Rc<Style>, children: Vec<Id>) -> Vec<Id> {
        let centered = |s: &mut Rc<Style>| {
            let s = Rc::make_mut(s);
            (s.text_align, s.text_indent) = (TextAlign::Center, Len::ZERO);
        };
        let (mut out, mut base) = (Vec::new(), Vec::new());
        for c in children {
            if self.boxes[c].style.display != Display::RubyText || self.view(|t| t.is_float(c) || t.is_out_of_flow(c)) {
                base.push(c);
                continue;
            }
            let line = self.anonymous(style, Display::Block, Kind::Lines, std::mem::take(&mut base));
            centered(&mut self.boxes[line].style);
            centered(&mut self.boxes[c].style);
            // Dopisku nie da się odizolować od podstawy.
            if self.boxes[c].style.rare.contain.any {
                Rc::make_mut(&mut Rc::make_mut(&mut self.boxes[c].style).rare).contain = Contain::NONE;
            }
            out.push(self.anonymous(style, Display::InlineBlock, Kind::Ruby, vec![line, c]));
        }
        if out.is_empty() || !self.view(|t| base.iter().all(|&c| t.is_blank_text(c))) {
            out.extend(base);
        }
        out
    }

    fn has_block_child(&mut self, id: Id) -> bool {
        self.view(|t| t.boxes[id].children.iter().any(|&c| t.in_flow_block(c)))
    }

    /// Kontener ma albo same bloki, albo same elementy śródliniowe. Mieszankę rozdzielamy pudełkami anonimowymi.
    fn wrap_inline(&mut self, id: Id) {
        if !self.has_block_child(id) {
            if self.boxes[id].kind == Kind::Block {
                self.boxes[id].kind = Kind::Lines;
            }
            return;
        }
        let style = self.boxes[id].style.clone();
        let mut children = std::mem::take(&mut self.boxes[id].children);
        let beside = |t: &Tree, c: Id| t.boxes[c].opened || !t.in_flow_block(c) && t.is_inline_level(c) && !t.is_blank_text(c) && !t.is_out_of_flow(c);
        if children.iter().any(|&c| self.boxes[c].opened) && self.view(|t| children.iter().filter(|&&c| beside(t, c)).count() > 1) {
            children = self.join_ends(children);
        }
        let mut out = Vec::new();
        let mut run: Vec<Id> = Vec::new();
        for c in children.into_iter().map(Some).chain([None]) {
            if let Some(c) = c
                && !self.view(|t| t.in_flow_block(c))
            {
                run.push(c);
                continue;
            }
            // Same białe znaki między blokami nie tworzą wiersza.
            let inline = self.view(|t| run.iter().any(|&r| t.is_inline_level(r) && !t.is_blank_text(r) && !t.is_out_of_flow(r)));
            if inline {
                // Wcięcie dostaje tylko pierwszy wiersz całego bloku.
                let later = self.view(|t| out.iter().any(|&o| t.in_flow_block(o)));
                let line = self.anonymous(&style, Display::Block, Kind::Lines, std::mem::take(&mut run));
                if later && style.text_indent != Len::ZERO {
                    Rc::make_mut(&mut self.boxes[line].style).text_indent = Len::ZERO;
                }
                out.push(line);
            } else {
                let kept = self.view(|t| run.drain(..).filter(|&r| !t.is_blank_text(r)).collect::<Vec<_>>());
                out.extend(kept);
            }
            out.extend(c);
        }
        self.boxes[id].children = out;
    }

    /// Elementy flex i grid: każde dziecko staje się blokiem, a luźny tekst osobnym elementem.
    fn wrap_items(&mut self, parent: &Style, children: Vec<Id>) -> Vec<Id> {
        let mut out = Vec::new();
        let mut run: Vec<Id> = Vec::new();
        for c in children.into_iter().map(Some).chain([None]) {
            if let Some(c) = c
                && matches!(self.boxes[c].kind, Kind::Text(_) | Kind::Break)
            {
                run.push(c);
                continue;
            }
            let text = std::mem::take(&mut run);
            // Same białe znaki nie tworzą elementu nawet przy `white-space: pre`.
            if text.iter().any(|&r| !matches!(&self.boxes[r].kind, Kind::Text(t) if t.chars().all(|c| c.is_ascii_whitespace()))) {
                out.push(self.anonymous(parent, Display::Block, Kind::Lines, text));
            }
            if let Some(c) = c {
                let b = &mut self.boxes[c];
                b.style = with_display(&b.style, blockify(b.style.display));
                b.item = true;
                if b.kind == Kind::Inline {
                    b.kind = Kind::Lines;
                }
                if self.boxes[c].captioned {
                    // Kontener rozciąga i dzieli całe pudełko, a tabela je wypełnia.
                    let table = self.boxes[c].children.iter().copied().find(|&t| self.boxes[t].kind == Kind::Table);
                    let inner = &mut self.boxes[table.unwrap_or(c)].style;
                    Rc::make_mut(inner).width = Size::Stretch;
                    if self.boxes[c].style.width == Size::FitContent {
                        Rc::make_mut(&mut self.boxes[c].style).width = Size::Auto;
                    }
                }
                out.push(c);
            }
        }
        out
    }

    /// Uzupełnia brakujące poziomy tabeli, np. komórkę bez wiersza.
    /// Komórki i wiersze poza tabelą dostają wspólną tabelę anonimową. Białe znaki między nimi znikają.
    fn adopt_stray(&mut self, parent: &Style, children: Vec<Id>) -> Vec<Id> {
        let stray = |b: &Self, c: Id| {
            let caption = matches!(b.boxes[c].kind, Kind::Block | Kind::Lines) && b.boxes[c].style.display == Display::Caption;
            caption || matches!(b.boxes[c].kind, Kind::Cell { .. } | Kind::Row | Kind::RowGroup | Kind::Column { .. })
        };
        if !children.iter().any(|&c| stray(self, c)) {
            return children;
        }
        let display = if parent.display == Display::Inline { Display::InlineTable } else { Display::Table };
        let mut out = Vec::new();
        let mut run: Vec<Id> = Vec::new();
        let mut blank: Vec<Id> = Vec::new();
        for c in children.into_iter().map(Some).chain([None]) {
            match c {
                Some(c) if stray(self, c) => {
                    blank.clear();
                    run.push(c);
                }
                Some(c) if !run.is_empty() && self.view(|t| t.is_blank_text(c)) => blank.push(c),
                _ => {
                    if !run.is_empty() {
                        self.container(None, Rc::new(Style::anonymous(parent, display)), std::mem::take(&mut run), &mut out);
                    }
                    out.append(&mut blank);
                    out.extend(c);
                }
            }
        }
        out
    }

    fn wrap_table(&mut self, parent: &Style, children: Vec<Id>, allowed: &[Display]) -> Vec<Id> {
        let mut out = Vec::new();
        let mut run: Vec<Id> = Vec::new();
        for c in children.into_iter().map(Some).chain([None]) {
            if let Some(c) = c {
                if self.view(|t| t.is_blank_text(c)) && run.is_empty() {
                    continue;
                }
                let proper = allowed.contains(&self.boxes[c].style.display) || self.view(|t| t.is_out_of_flow(c));
                if !proper {
                    run.push(c);
                    continue;
                }
            }
            let stray = std::mem::take(&mut run);
            // Same odstępy między częściami tabeli znikają także przy `white-space: pre`.
            let blank = |&c: &Id| matches!(&self.boxes[c].kind, Kind::Text(t) if t.chars().all(|c| c.is_ascii_whitespace()));
            if !stray.iter().all(blank) {
                let display = allowed[0];
                self.container(None, Rc::new(Style::anonymous(parent, display)), stray, &mut out);
            }
            out.extend(c);
        }
        out
    }
}

/// Where the first letter ends: with the spaces and punctuation before it and the punctuation behind it.
fn letter_end(s: &str, dutch: bool) -> usize {
    use swash::text::{Category, Codepoint};
    let kind = |c: char| c.properties().category();
    let opens = |c: char| matches!(kind(c), Category::OpenPunctuation | Category::DashPunctuation);
    let punctuation = |c: char| opens(c) || matches!(kind(c), Category::ConnectorPunctuation | Category::ClosePunctuation | Category::InitialPunctuation | Category::FinalPunctuation | Category::OtherPunctuation);
    let mark = |c: char| matches!(kind(c), Category::NonspacingMark | Category::SpacingMark | Category::EnclosingMark);
    // Signs that join two consonants into one shape.
    let joins = |c: char| matches!(c, '\u{94D}' | '\u{9CD}' | '\u{ACD}' | '\u{B4D}' | '\u{C4D}' | '\u{D4D}');
    let mut chars = s.char_indices().peekable();
    while chars.next_if(|c| c.1.is_whitespace()).is_some() {}
    if chars.next_if(|c| punctuation(c.1)).is_some() {
        while chars.next_if(|c| punctuation(c.1) || mark(c.1) || c.1.is_whitespace()).is_some() {}
    }
    let Some((_, first)) = chars.next_if(|c| !c.1.is_whitespace()) else { return chars.peek().map_or(s.len(), |c| c.0) };
    // A flag is a pair of characters, U+200D joins a compound emoji, and in Dutch "ij" is one letter.
    let flag = |c: char| ('\u{1F1E6}'..='\u{1F1FF}').contains(&c);
    chars.next_if(|c| flag(first) && flag(c.1) || dutch && matches!((first, c.1), ('I', 'J') | ('i', 'j')));
    while let Some((_, c)) = chars.next_if(|c| mark(c.1) || matches!(c.1, '\u{200D}' | '\u{1F3FB}'..='\u{1F3FF}')) {
        chars.next_if(|n| c == '\u{200D}' || joins(c) && n.1.is_alphabetic());
    }
    let mut end = chars.peek().map_or(s.len(), |c| c.0);
    // Spaces other than those between words may stand before the punctuation.
    let thin = |c: char| kind(c) == Category::SpaceSeparator && !matches!(c, ' ' | '\u{A0}' | '\u{1680}' | '\u{3000}');
    for (i, c) in s[end..].char_indices().map(|c| (end + c.0, c.1)).collect::<Vec<_>>() {
        if punctuation(c) && !opens(c) || mark(c) && end == i {
            end = i + c.len_utf8();
        } else if !thin(c) {
            break;
        }
    }
    end
}
