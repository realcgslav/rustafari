//! Drzewo pudełek: DOM i style zamienione na strukturę, którą da się układać.

use rf_css::{
    Cascade, Len, Pseudo, State, Style,
    cascade::blockify,
    style::{Content, Display, Float, ListStyle, Position, Size, WhiteSpace},
};
use rf_dom::{Document, NodeData, NodeId, Ns};
use std::rc::Rc;

pub type Id = usize;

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
    Table,
    RowGroup,
    Row,
    Cell { colspan: usize, rowspan: usize },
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
    pub marker: Option<Rc<str>>,
    /// Naturalny rozmiar treści: obrazu albo pola formularza.
    pub natural: Option<(f32, f32)>,
    /// Najmniejsza i największa sensowna szerokość, liczone raz.
    pub(crate) intrinsic: Option<(f32, f32)>,
}

pub struct Tree {
    pub boxes: Vec<Box>,
    pub root: Id,
}

impl Tree {
    pub fn is_out_of_flow(&self, id: Id) -> bool {
        matches!(self.boxes[id].style.position, Position::Absolute | Position::Fixed) && !matches!(self.boxes[id].kind, Kind::Text(_) | Kind::Break)
    }

    pub fn is_float(&self, id: Id) -> bool {
        self.boxes[id].style.float != Float::None && !matches!(self.boxes[id].kind, Kind::Text(_) | Kind::Break)
    }

    pub fn is_inline_level(&self, id: Id) -> bool {
        let b = &self.boxes[id];
        matches!(b.kind, Kind::Text(_) | Kind::Break | Kind::Inline)
            || matches!(
                b.style.display,
                Display::Inline | Display::InlineBlock | Display::InlineFlex | Display::InlineGrid | Display::InlineTable
            )
    }

    fn in_flow_block(&self, id: Id) -> bool {
        !self.is_inline_level(id) && !self.is_float(id) && !self.is_out_of_flow(id)
    }

    fn is_blank_text(&self, id: Id) -> bool {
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
pub type NaturalOf<'a> = &'a dyn Fn(NodeId) -> Option<Natural>;

pub struct Builder<'a> {
    pub doc: &'a Document,
    pub cascade: &'a mut Cascade,
    pub state: &'a State,
    pub natural: NaturalOf<'a>,
    boxes: Vec<Box>,
    quotes: usize,
}

pub fn build(doc: &Document, cascade: &mut Cascade, state: &State, natural: NaturalOf) -> Option<Tree> {
    let html = doc.children(NodeId::ROOT).find(|&n| doc.element_name(n).is_some())?;
    let mut b = Builder { doc, cascade, state, natural, boxes: Vec::new(), quotes: 0 };
    let style = b.cascade.style(doc, html, None, state);
    let mut out = Vec::new();
    b.element(html, style, &mut out);
    let root = *out.first()?;
    let mut tree = Tree { boxes: b.boxes, root };
    if tree.boxes[root].kind == Kind::Inline {
        tree.boxes[root].kind = Kind::Lines;
    }
    Some(tree)
}

/// Przenosi wartość z klona stylu, gdy trzeba zmienić pojedyncze pole.
fn with_display(style: &Rc<Style>, display: Display) -> Rc<Style> {
    if style.display == display { style.clone() } else { Rc::new(Style { display, ..(**style).clone() }) }
}

impl Builder<'_> {
    fn push(&mut self, node: Option<NodeId>, style: Rc<Style>, kind: Kind, children: Vec<Id>) -> Id {
        self.boxes.push(Box {
            node,
            style,
            kind,
            children,
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0,
            border: Edges::default(),
            padding: Edges::default(),
            margin: Edges::default(),
            lines: Vec::new(),
            baseline: None,
            marker: None,
            natural: None,
            intrinsic: None,
        });
        self.boxes.len() - 1
    }

    /// Pudełko bez elementu, które grupuje dzieci rodzica.
    fn anonymous(&mut self, parent: &Style, display: Display, kind: Kind, children: Vec<Id>) -> Id {
        let style = Rc::new(Style::anonymous(parent, display));
        self.push(None, style, kind, children)
    }

    fn text(&mut self, node: Option<NodeId>, parent: &Rc<Style>, s: &str) -> Id {
        self.push(node, parent.clone(), Kind::Text(s.into()), Vec::new())
    }

    fn children_of(&mut self, n: NodeId, style: &Rc<Style>) -> Vec<Id> {
        let mut out = Vec::new();
        self.pseudo(n, Pseudo::Before, style, &mut out);
        if let Some(v) = self.control_text(n) {
            out.push(self.text(Some(n), style, &v.0));
            if v.1 {
                let placeholder = self.cascade.pseudo(self.doc, n, Pseudo::Placeholder, style, self.state);
                let id = *out.last().unwrap();
                self.boxes[id].style = placeholder.unwrap_or(style.clone());
            }
        } else {
            let mut child = self.doc.first_child(n);
            while let Some(c) = child {
                child = self.doc.next(c);
                match self.doc.data(c) {
                    NodeData::Text(_) => {
                        let id = self.text(Some(c), style, self.doc.text(c).unwrap());
                        out.push(id);
                    }
                    NodeData::Element { .. } => {
                        let s = self.cascade.style(self.doc, c, Some(style), self.state);
                        self.element(c, s, &mut out);
                    }
                    _ => {}
                }
            }
        }
        self.pseudo(n, Pseudo::After, style, &mut out);
        out
    }

    /// Tekst widoczny w polu formularza i czy to podpowiedź. `None` dla zwykłych elementów.
    fn control_text(&self, n: NodeId) -> Option<(String, bool)> {
        let d = self.doc;
        let kind = d.attr(n, "type").unwrap_or("text").to_ascii_lowercase();
        let value = d.attr(n, "value");
        if d.is_html(n, "input") {
            return Some(match kind.as_str() {
                "submit" => (value.unwrap_or("Wyślij").to_owned(), false),
                "reset" => (value.unwrap_or("Resetuj").to_owned(), false),
                "button" => (value.unwrap_or_default().to_owned(), false),
                "checkbox" | "radio" | "range" | "color" | "image" => (String::new(), false),
                "file" => ("Wybierz plik".into(), false),
                "password" => ("•".repeat(value.unwrap_or_default().chars().count()), false),
                _ => match value.filter(|v| !v.is_empty()) {
                    Some(v) => (v.to_owned(), false),
                    None => (d.attr(n, "placeholder").unwrap_or_default().to_owned(), true),
                },
            });
        }
        if d.is_html(n, "textarea") {
            let t = d.text_content(n);
            return Some(if t.is_empty() { (d.attr(n, "placeholder").unwrap_or_default().to_owned(), true) } else { (t, false) });
        }
        if d.is_html(n, "select") && d.attr(n, "multiple").is_none() {
            let options: Vec<_> = d.descendants(n).filter(|&o| d.is_html(o, "option")).collect();
            let chosen = options.iter().rfind(|&&o| d.attr(o, "selected").is_some()).or(options.first());
            let label = chosen.map(|&o| d.text_content(o).split_whitespace().collect::<Vec<_>>().join(" "));
            return Some((label.unwrap_or_default(), false));
        }
        None
    }

    fn pseudo(&mut self, n: NodeId, which: Pseudo, own: &Rc<Style>, out: &mut Vec<Id>) {
        let Some(style) = self.cascade.pseudo(self.doc, n, which, own, self.state) else { return };
        let Some(content) = style.content.clone().filter(|_| style.display != Display::None) else { return };
        let mut text = String::new();
        for c in content.iter() {
            match c {
                Content::Text(t) => text += t,
                Content::Attr(a) => text += self.doc.attr(n, a).unwrap_or_default(),
                Content::OpenQuote => {
                    text += if self.quotes.is_multiple_of(2) { "„" } else { "‚" };
                    self.quotes += 1;
                }
                Content::CloseQuote => {
                    self.quotes = self.quotes.saturating_sub(1);
                    text += if self.quotes.is_multiple_of(2) { "”" } else { "’" };
                }
                Content::Url(_) | Content::Counter(_) => {}
            }
        }
        let children = if text.is_empty() { vec![] } else { vec![self.text(None, &style, &text)] };
        self.container(None, style, children, out);
    }

    fn element(&mut self, n: NodeId, style: Rc<Style>, out: &mut Vec<Id>) {
        let d = self.doc;
        if style.display == Display::None {
            return;
        }
        if d.is_html(n, "br") {
            out.push(self.push(Some(n), style, Kind::Break, vec![]));
            return;
        }
        let tag = if d.ns(n) == Some(Ns::Html) { d.tag(n).unwrap() } else { "" };
        let svg = d.ns(n) == Some(Ns::Svg);
        if svg || matches!(tag, "img" | "video" | "canvas" | "iframe" | "embed" | "object") {
            let natural = (self.natural)(n);
            let alt = d.attr(n, "alt").unwrap_or_default();
            if tag == "img" && natural.is_none() && !alt.is_empty() && matches!(style.width, Size::Auto) {
                // Brak obrazu: pokazujemy tekst zastępczy.
                let t = self.text(Some(n), &style, alt);
                out.push(self.push(Some(n), with_display(&style, Display::Inline), Kind::Inline, vec![t]));
                return;
            }
            let id = self.push(Some(n), style, Kind::Replaced, vec![]);
            let default = if tag == "img" { (0.0, 0.0) } else { (300.0, 150.0) };
            self.boxes[id].natural = Some(match natural {
                // Znane są same proporcje: szerokość wynika z miejsca, a wysokość z niej.
                Some(Natural { w: None, h: None, ratio: Some(r) }) => {
                    let style = Rc::make_mut(&mut self.boxes[id].style);
                    style.aspect_ratio = style.aspect_ratio.or(Some(r));
                    (0.0, 0.0)
                }
                Some(n) => n.within((300.0, 150.0)),
                None => default,
            });
            out.push(id);
            return;
        }
        if style.display == Display::Contents {
            let children = self.children_of(n, &style);
            out.extend(children);
            return;
        }
        let children = self.children_of(n, &style);
        let marker = (style.display == Display::ListItem).then(|| self.marker(n, &style)).flatten();
        let first = out.len();
        self.container(Some(n), style.clone(), children, out);
        let Some(&id) = out.get(first) else { return };
        match marker {
            Some(m) if style.list_inside => {
                let t = self.text(None, &style, &m);
                match self.boxes[id].kind {
                    Kind::Lines => self.boxes[id].children.insert(0, t),
                    _ => {
                        let line = self.anonymous(&style, Display::Block, Kind::Lines, vec![t]);
                        self.boxes[id].children.insert(0, line);
                    }
                }
            }
            m => self.boxes[id].marker = m,
        }
        let num = |a: &str| d.attr(n, a).and_then(|v| v.trim().parse::<f32>().ok()).filter(|v| *v > 0.0);
        // Szerokość pola tekstowego zależy od liczby znaków, jak w Chrome.
        let ch = style.font_size * 0.5;
        self.boxes[id].natural = match tag {
            "input" if !matches!(d.attr(n, "type").unwrap_or("text"), "submit" | "button" | "reset" | "checkbox" | "radio" | "file" | "image") => {
                Some((num("size").map_or(149.0, |s| s * ch + ch), 0.0))
            }
            "textarea" => Some((num("cols").unwrap_or(20.0) * style.font_size * 0.6 + 16.0, num("rows").unwrap_or(2.0) * (style.font_size * 1.15).round())),
            _ => None,
        };
    }

    fn marker(&self, n: NodeId, style: &Style) -> Option<Rc<str>> {
        let d = self.doc;
        let number = || {
            let mut items = std::iter::successors(Some(n), |&p| d.prev(p)).filter(|&p| d.is_html(p, "li"));
            let mut count = 0;
            let from = items.find_map(|li| {
                count += 1;
                d.attr(li, "value").and_then(|v| v.trim().parse::<i32>().ok())
            });
            let start = || d.parent(n).and_then(|p| d.attr(p, "start")).and_then(|v| v.trim().parse().ok()).unwrap_or(1);
            from.unwrap_or_else(start) + count - 1
        };
        let alpha = |base: u8| {
            let (mut i, mut s) = (number().max(1), Vec::new());
            while i > 0 {
                s.push((base + ((i - 1) % 26) as u8) as char);
                i = (i - 1) / 26;
            }
            s.iter().rev().collect::<String>()
        };
        Some(match style.list_style_type {
            ListStyle::None => return None,
            ListStyle::Disc => "• ".into(),
            ListStyle::Circle => "◦ ".into(),
            ListStyle::Square => "▪ ".into(),
            ListStyle::Decimal => format!("{}. ", number()).into(),
            ListStyle::DecimalLeadingZero => format!("{:02}. ", number()).into(),
            ListStyle::LowerAlpha | ListStyle::LowerLatin => format!("{}. ", alpha(b'a')).into(),
            ListStyle::UpperAlpha | ListStyle::UpperLatin => format!("{}. ", alpha(b'A')).into(),
            ListStyle::LowerRoman => format!("{}. ", roman(number())).into(),
            ListStyle::UpperRoman => format!("{}. ", roman(number()).to_uppercase()).into(),
        })
    }

    /// Tworzy pudełko o rodzaju wynikającym z `display` i porządkuje jego dzieci.
    fn container(&mut self, node: Option<NodeId>, style: Rc<Style>, children: Vec<Id>, out: &mut Vec<Id>) {
        let kind = match style.display {
            Display::Flex | Display::InlineFlex => Kind::Flex,
            Display::Grid | Display::InlineGrid => Kind::Grid,
            Display::Table | Display::InlineTable => Kind::Table,
            Display::RowGroup | Display::HeaderGroup | Display::FooterGroup => Kind::RowGroup,
            Display::Row => Kind::Row,
            Display::Column | Display::ColumnGroup => return,
            Display::Cell => {
                let span = |a| node.and_then(|n| self.doc.attr(n, a)).and_then(|v| v.trim().parse().ok()).unwrap_or(1usize).clamp(1, 1000);
                Kind::Cell { colspan: span("colspan"), rowspan: span("rowspan") }
            }
            Display::Inline => Kind::Inline,
            _ => Kind::Block,
        };
        let children = match kind {
            Kind::Flex | Kind::Grid => self.wrap_items(&style, children),
            Kind::Table => self.wrap_table(&style, children, &[Display::RowGroup, Display::HeaderGroup, Display::FooterGroup, Display::Caption]),
            Kind::RowGroup => self.wrap_table(&style, children, &[Display::Row]),
            Kind::Row => self.wrap_table(&style, children, &[Display::Cell]),
            _ => children,
        };
        let captions: Vec<Id> = if kind == Kind::Table { children.iter().copied().filter(|&c| self.boxes[c].style.display == Display::Caption).collect() } else { vec![] };
        if !captions.is_empty() {
            let rows = children.into_iter().filter(|c| !captions.contains(c)).collect();
            out.push(self.captioned_table(node, style, captions, rows));
            return;
        }
        let id = self.push(node, style.clone(), kind.clone(), children);
        match kind {
            Kind::Inline => {
                // Blok wewnątrz elementu śródliniowego (`<a><div>`) zamienia go w kontener blokowy.
                if self.has_block_child(id) {
                    self.boxes[id].style = with_display(&style, Display::Block);
                    self.boxes[id].kind = Kind::Block;
                    self.wrap_inline(id);
                }
            }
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
        let outer = Style {
            position: t.position, float: t.float, clear: t.clear, z_index: t.z_index,
            top: t.top.clone(), right: t.right.clone(), bottom: t.bottom.clone(), left: t.left.clone(),
            margin_top: t.margin_top.clone(), margin_right: t.margin_right.clone(), margin_bottom: t.margin_bottom.clone(), margin_left: t.margin_left.clone(),
            width: if auto { Size::FitContent } else { t.width.clone() },
            border_box: true,
            ..Style::anonymous(&style, display)
        };
        let inner = Style {
            display: Display::Table, position: Position::Static, float: Float::None,
            margin_top: zero.clone(), margin_right: zero.clone(), margin_bottom: zero.clone(), margin_left: zero,
            width: if auto { Size::Auto } else { Size::Len(Len::pct(1.0)) },
            ..t
        };
        let table = self.push(node, Rc::new(inner), Kind::Table, rows);
        let below = self.boxes[captions[0]].style.caption_bottom;
        for &c in &captions {
            // Podpis zawija się do szerokości tabeli, zamiast ją rozpychać.
            self.boxes[c].intrinsic = Some((0.0, 0.0));
            self.boxes[c].style = with_display(&self.boxes[c].style, Display::Block);
        }
        let mut children = captions;
        children.insert(if below { 0 } else { children.len() }, table);
        self.push(None, Rc::new(outer), Kind::Block, children)
    }

    fn view<T>(&mut self, f: impl FnOnce(&Tree) -> T) -> T {
        let tree = Tree { boxes: std::mem::take(&mut self.boxes), root: 0 };
        let r = f(&tree);
        self.boxes = tree.boxes;
        r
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
        let children = std::mem::take(&mut self.boxes[id].children);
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
                out.push(self.anonymous(&style, Display::Block, Kind::Lines, std::mem::take(&mut run)));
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
            if self.view(|t| text.iter().any(|&r| !t.is_blank_text(r))) {
                out.push(self.anonymous(parent, Display::Block, Kind::Lines, text));
            }
            if let Some(c) = c {
                let b = &mut self.boxes[c];
                b.style = with_display(&b.style, blockify(b.style.display));
                if b.kind == Kind::Inline {
                    b.kind = Kind::Lines;
                }
                out.push(c);
            }
        }
        out
    }

    /// Uzupełnia brakujące poziomy tabeli, np. komórkę bez wiersza.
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
            if !stray.is_empty() {
                let display = allowed[0];
                self.container(None, Rc::new(Style::anonymous(parent, display)), stray, &mut out);
            }
            out.extend(c);
        }
        out
    }
}

fn roman(mut n: i32) -> String {
    const R: [(i32, &str); 13] = [
        (1000, "m"), (900, "cm"), (500, "d"), (400, "cd"), (100, "c"), (90, "xc"), (50, "l"), (40, "xl"), (10, "x"), (9, "ix"),
        (5, "v"), (4, "iv"), (1, "i"),
    ];
    let mut s = String::new();
    for (v, r) in R {
        while n >= v {
            s += r;
            n -= v;
        }
    }
    s
}
