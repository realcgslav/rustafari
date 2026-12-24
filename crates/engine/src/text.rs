//! Położenia w tekście: kursor w polu, zaznaczenie na stronie i przewijanie do wskazanego miejsca.

use crate::{
    edit::{Edit, Step, word_at},
    page::Page,
};
use rf_css::{Color, Pseudo, SELECTED, Style, style::Size};
use rf_dom::{Control, NodeId};
use rf_layout::{Frag, Id, Kind, Tree, backwards, clusters, spec, x_at};
use rf_render::{Mark, Motion, Rect};
use rf_script::Fit;
use rf_text::{Fonts, Run};
use std::{collections::HashMap, ops::Range};

/// The background and, when it changes, the text colour of selected text.
type Colors = Option<(Color, Option<Color>)>;

/// The byte at which `i` UTF-16 units of the text end.
fn byte_of(s: &str, i: usize) -> usize {
    let mut units = 0;
    s.char_indices().find(|(_, c)| { units += c.len_utf16(); units > i }).map_or(s.len(), |c| c.0)
}

/// The same place in another version of the text, which differs in white space: the source keeps all of it and the layout collapses it.
fn carry(from: &str, at: usize, to: &str) -> usize {
    let solid = |c: &char| !c.is_whitespace();
    let count = from[..at].chars().filter(solid).count();
    let spaces = from[..at].chars().rev().take_while(|c| !solid(c)).count();
    let start = if count == 0 { 0 } else { to.char_indices().filter(|c| solid(&c.1)).nth(count - 1).map_or(to.len(), |(i, c)| i + c.len_utf8()) };
    start + to[start..].chars().take_while(|c| !solid(c)).take(spaces).map(char::len_utf8).sum::<usize>()
}

/// Miejsce w tekście strony. Bajt liczy się w tekście po złączeniu białych znaków, więc przeżywa przeliczenie układu.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Pos {
    pub node: NodeId,
    pub at: usize,
}

/// Wiersz pola: zakres bajtów i numer wiersza w układzie.
struct Row {
    start: usize,
    end: usize,
}

/// Wiersze pola tekstowego.
struct Rows<'a> {
    id: Id,
    owner: Id,
    text: &'a str,
    list: Vec<Row>,
}

pub fn text_of(tree: &Tree, id: Id) -> &str {
    if let Kind::Text(t) = &tree.boxes[id].kind { t } else { "" }
}

/// Bajt najbliższy położeniu `x` względem początku części wiersza.
fn byte_at(runs: &[Run], x: f32, text: &str) -> usize {
    let after = |at: usize| at + text[at..].chars().next().map_or(0, char::len_utf8);
    if backwards(runs) {
        // Za literą jest się po jej lewej stronie, a kolejne glify to coraz wcześniejsze litery.
        let mut next = clusters(runs).map_or(0, |c| after(c.1));
        for g in runs.iter().flat_map(|r| &r.glyphs) {
            if x < g.x + g.advance / 2.0 {
                return next;
            }
            next = g.cluster as usize;
        }
        return next;
    }
    let mut last = 0;
    for g in runs.iter().flat_map(|r| &r.glyphs) {
        if x < g.x + g.advance / 2.0 {
            return g.cluster as usize;
        }
        last = g.cluster as usize;
    }
    after(last)
}

fn dist(v: f32, (a, b): (f32, f32)) -> f32 {
    (a - v).max(v - b).max(0.0)
}

/// Numer wiersza, który leży najbliżej `y`.
fn nearest(lines: &[rf_layout::Line], y: f32) -> usize {
    let far = |l: &rf_layout::Line| dist(y, (l.y, l.y + l.h));
    (0..lines.len()).min_by(|&a, &b| far(&lines[a]).total_cmp(&far(&lines[b]))).unwrap_or(0)
}

impl Page {
    fn rows(&self, n: NodeId) -> Option<Rows<'_>> {
        let (tree, _) = self.view.as_ref()?;
        let mut id = tree.box_of(n)?;
        while tree.boxes[id].lines.is_empty() {
            id = *tree.boxes[id].children.first()?;
        }
        let owner = *tree.boxes[id].children.iter().find(|&&c| matches!(tree.boxes[c].kind, Kind::Text(_)))?;
        let last = |l: &rf_layout::Line| l.frags.iter().filter_map(|f| if let Frag::Text { runs, .. } = f { Some(clusters(runs)?.1) } else { None }).max();
        let text = text_of(tree, owner);
        let mut start = 0;
        let list = tree.boxes[id].lines.iter().map(|l| {
            let end = last(l).map_or(start, |c| c + text[c..].chars().next().map_or(0, char::len_utf8));
            // Spacje na końcu wiersza nie mają glifów, a znak nowego wiersza należy do niego, a nie do następnego.
            let rest = text[end..].trim_start_matches([' ', '\t']);
            let row = Row { start, end };
            start = text.len() - rest.strip_prefix('\n').unwrap_or(rest).len();
            row
        });
        let list = list.collect();
        Some(Rows { id, owner, text, list })
    }

    /// Hasło pokazujemy jako kropki po trzy bajty, więc położenia trzeba przeliczać w obie strony.
    fn shown(&self, n: NodeId, at: usize) -> usize {
        if self.doc.control(n) == Some(Control::Password) { self.doc.value(n)[..at].chars().count() * '•'.len_utf8() } else { at }
    }

    /// Prostokąt miejsca `at` w wartości pola, we współrzędnych układu.
    pub(crate) fn place(&self, n: NodeId, at: usize, fonts: &Fonts) -> Option<(Id, Rect)> {
        let rows = self.rows(n)?;
        let (tree, _) = self.view.as_ref()?;
        let at = self.shown(n, at);
        let i = rows.list.iter().rposition(|r| r.start <= at)?;
        let (row, line, b) = (&rows.list[i], &tree.boxes[rows.id].lines[i], &tree.boxes[rows.id]);
        // Miejsce należy do ostatniej części, która zaczyna się przed nim.
        let parts = line.frags.iter().filter_map(|f| if let Frag::Text { x, runs, .. } = f { Some((clusters(runs)?.0, x, runs)) } else { None });
        let part = parts.filter(|p| p.0 <= at).max_by_key(|p| p.0).map(|(_, x, runs)| x + x_at(runs, at));
        let turn = tree.turn(rows.id);
        let mut x = part.unwrap_or_else(|| turn.inverse().rect((b.x, b.y, b.w, b.h)).0 + turn.back(b.border).left + turn.back(b.padding).left);
        if at > row.end && at <= rows.text.len() {
            x += fonts.width(&rows.text[row.end..at].replace('\n', ""), &spec(&tree.boxes[rows.owner].style));
        }
        Some((rows.id, turn.rect((x, line.y, 1.0, line.h)).into()))
    }

    pub(crate) fn caret(&self, fonts: &Fonts) -> Option<(Id, Rect)> {
        self.place(self.state.focus?, self.edit.as_ref().filter(|e| e.range().is_empty())?.caret(), fonts)
    }

    /// Miejsce w wartości pola pod punktem układu.
    pub(crate) fn offset_at(&self, n: NodeId, at: (f32, f32)) -> usize {
        let value = self.doc.value(n);
        let (Some(rows), Some((tree, _))) = (self.rows(n), &self.view) else { return value.len() };
        let lines = &tree.boxes[rows.id].lines;
        let (x, y) = tree.turn(rows.id).inverse().point(at);
        let i = nearest(lines, y);
        let parts = lines[i].frags.iter().filter_map(|f| if let Frag::Text { x: fx, w, runs, .. } = f { Some((dist(x, (*fx, fx + w)), fx, runs)) } else { None });
        let part = parts.min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, fx, runs)| byte_at(runs, x - fx, rows.text));
        let at = part.unwrap_or(rows.list[i].start);
        if self.doc.control(n) == Some(Control::Password) {
            return value.char_indices().nth(at / '•'.len_utf8()).map_or(value.len(), |c| c.0);
        }
        at.min(value.len())
    }

    /// Miejsce o `step` wierszy dalej i jego odległość od początku wiersza, którą można podać przy następnym kroku.
    /// Poza pierwszym i ostatnim wierszem idzie na skraj tekstu.
    pub(crate) fn row_step(&self, n: NodeId, from: Rect, column: Option<f32>, step: isize) -> Option<(usize, f32)> {
        let rows = self.rows(n)?;
        let tree = &self.view.as_ref()?.0;
        let (lines, turn) = (&tree.boxes[rows.id].lines, tree.turn(rows.id));
        let (x, y, _, h) = turn.inverse().rect((from.x0, from.y0, from.w(), from.h()));
        let x = column.unwrap_or(x);
        let to = nearest(lines, y + h / 2.0).checked_add_signed(step).and_then(|i| lines.get(i));
        Some((to.map_or(if step < 0 { 0 } else { self.doc.value(n).len() }, |l| self.offset_at(n, turn.point((x, l.y + l.h / 2.0)))), x))
    }

    // --- Zaznaczenie ---

    /// Pudełka tekstu, który da się zaznaczyć, w kolejności dokumentu.
    pub(crate) fn texts(&self) -> Vec<Id> {
        let Some((tree, _)) = &self.view else { return vec![] };
        let (mut out, mut stack) = (vec![], vec![tree.root]);
        while let Some(id) = stack.pop() {
            let b = &tree.boxes[id];
            if matches!(b.kind, Kind::Text(_)) {
                if b.node.is_some() && b.style.selectable && b.seen() {
                    out.push(id);
                }
            } else if b.node.is_none_or(|n| self.doc.control(n).is_none()) {
                stack.extend(b.children.iter().rev());
            }
        }
        out
    }

    /// Miejsce w tekście najbliższe punktowi okna.
    pub(crate) fn pos_at(&self, at: (f32, f32)) -> Option<Pos> {
        let (tree, list) = self.view.as_ref()?;
        let hit = list.hit(tree, at, self.scroll);
        let (start, (x, y)) = hit.map_or((tree.root, (at.0 + self.scroll.0, at.1 + self.scroll.1)), |h| (h.lines.unwrap_or(h.id), h.at));
        let mut best: Option<((f32, f32), Pos)> = None;
        let mut stack = vec![start];
        while let Some(id) = stack.pop() {
            let b = &tree.boxes[id];
            if b.node.is_some_and(|n| self.doc.control(n).is_some()) {
                continue;
            }
            stack.extend(&b.children);
            // Odległość liczy się wzdłuż i w poprzek wierszy, także pionowych.
            let (x, y) = tree.turn(id).inverse().point((x, y));
            for l in &b.lines {
                let dy = dist(y, (l.y, l.y + l.h));
                if best.is_some_and(|b| b.0.0 < dy) {
                    continue;
                }
                for f in &l.frags {
                    let Frag::Text { owner, x: fx, w, runs, .. } = f else { continue };
                    let (o, d) = (&tree.boxes[*owner], (dy, dist(x, (*fx, fx + w))));
                    if let Some(node) = o.node.filter(|_| o.style.selectable && o.seen())
                        && best.is_none_or(|b| d < b.0)
                    {
                        best = Some((d, Pos { node, at: byte_at(runs, x - fx, text_of(tree, *owner)) }));
                    }
                }
            }
        }
        best.map(|b| b.1)
    }

    /// Zaznacza słowo albo cały akapit wokół miejsca.
    pub(crate) fn select_around(&mut self, p: Pos, paragraph: bool) {
        let Some((tree, _)) = &self.view else { return };
        let texts = self.texts();
        let Some(&id) = texts.iter().find(|&&t| tree.boxes[t].node == Some(p.node)) else { return };
        self.selection = Some(if paragraph {
            let holds = |b: &rf_layout::Box| b.lines.iter().flat_map(|l| &l.frags).any(|f| matches!(f, Frag::Text { owner, .. } if *owner == id));
            let Some(container) = tree.boxes.iter().rfind(|b| holds(b)) else { return };
            let owners: Vec<Id> = container.lines.iter().flat_map(|l| &l.frags).filter_map(|f| if let Frag::Text { owner, .. } = f { Some(*owner) } else { None }).filter(|o| texts.contains(o)).collect();
            let (a, b) = (owners[0], owners[owners.len() - 1]);
            (Pos { node: tree.boxes[a].node.unwrap(), at: 0 }, Pos { node: tree.boxes[b].node.unwrap(), at: text_of(tree, b).len() })
        } else {
            let r = word_at(text_of(tree, id), p.at);
            (Pos { at: r.start, ..p }, Pos { at: r.end, ..p })
        });
    }

    pub(crate) fn select_page(&mut self) {
        let (texts, Some((tree, _))) = (self.texts(), &self.view) else { return };
        if let (Some(&a), Some(&b)) = (texts.first(), texts.last()) {
            self.selection = Some((Pos { node: tree.boxes[a].node.unwrap(), at: 0 }, Pos { node: tree.boxes[b].node.unwrap(), at: text_of(tree, b).len() }));
        }
    }

    /// Zaznaczone zakresy pudełek tekstu.
    fn picked(&self) -> Vec<(Id, Range<usize>)> {
        let (Some((a, b)), Some((tree, _))) = (self.selection.filter(|s| s.0 != s.1), &self.view) else { return vec![] };
        let texts = self.texts();
        let find = |p: Pos| texts.iter().position(|&t| tree.boxes[t].node == Some(p.node)).map(|i| (i, p.at));
        let (Some(a), Some(b)) = (find(a), find(b)) else { return vec![] };
        let (a, b) = (a.min(b), a.max(b));
        let range = |i: usize| {
            let len = text_of(tree, texts[i]).len();
            (if i == a.0 { a.1.min(len) } else { 0 })..(if i == b.0 { b.1.min(len) } else { len })
        };
        (a.0..=b.0).map(|i| (texts[i], range(i))).filter(|p| !p.1.is_empty()).collect()
    }

    /// Zaznaczony tekst z podziałem na wiersze takim, jaki widać na stronie.
    pub fn selected_text(&self) -> String {
        if let Some(text) = self.focus_peek(Page::selected_text) {
            return text;
        }
        if let Some(e) = self.edit.as_ref().filter(|e| !e.range().is_empty()) {
            // Hasła nie da się wynieść z pola przez schowek.
            let secret = self.state.focus.is_some_and(|n| self.doc.control(n) == Some(Control::Password));
            return if secret { String::new() } else { e.selected().to_owned() };
        }
        let Some((tree, _)) = &self.view else { return String::new() };
        let picked: HashMap<Id, Range<usize>> = self.picked().into_iter().collect();
        if picked.is_empty() {
            return String::new();
        }
        enum Ev {
            Enter(Id),
            Break(usize),
        }
        // Odstęp zapisujemy dopiero przed kolejnym tekstem, więc nie ma pustych wierszy na początku i na końcu.
        let (mut out, mut gap, mut tab) = (String::new(), 0, false);
        let mut stack = vec![Ev::Enter(tree.root)];
        while let Some(ev) = stack.pop() {
            let id = match ev {
                Ev::Enter(id) => id,
                Ev::Break(n) => {
                    gap = gap.max(n);
                    continue;
                }
            };
            let b = &tree.boxes[id];
            match &b.kind {
                Kind::Text(t) => {
                    if let Some(r) = picked.get(&id) {
                        if !out.is_empty() {
                            out += &if gap == 0 && tab { "\t".into() } else { "\n".repeat(gap) };
                        }
                        (gap, tab) = (0, false);
                        out += &t[r.clone()].replace('\u{A0}', " ");
                    }
                    continue;
                }
                Kind::Break => gap += 1,
                Kind::Cell { .. } => tab = true,
                _ if !tree.is_inline_level(id) => {
                    let n = if b.node.is_some_and(|n| self.doc.is_html(n, "p")) { 2 } else { 1 };
                    // Pojedyncza komórka nie łamie wiersza tabeli.
                    if b.node.is_some() || !matches!(b.kind, Kind::Lines) {
                        gap = gap.max(n);
                        stack.push(Ev::Break(n));
                    }
                }
                _ => {}
            }
            stack.extend(b.children.iter().rev().map(|&c| Ev::Enter(c)));
        }
        out
    }

    /// Składa podświetlenia z zaznaczenia, pola z fokusem i wyszukiwania.
    pub(crate) fn remark(&mut self) {
        self.refind();
        self.settle_choice();
        let mut picked = self.picked();
        if let (Some(e), Some(n)) = (self.edit.as_ref().filter(|e| !e.range().is_empty()), self.state.focus)
            && let Some(rows) = self.rows(n)
        {
            let r = e.range();
            picked.push((rows.owner, self.shown(n, r.start)..self.shown(n, r.end)));
        }
        let mut known = HashMap::new();
        let mut marks = Vec::with_capacity(picked.len());
        for (owner, r) in picked {
            let (color, ink) = self.selection_colors(owner, &mut known).unwrap_or((SELECTED, None));
            marks.push(Mark { owner, from: r.start as u32, to: r.end as u32, color, ink });
        }
        marks.extend(self.find.marks());
        marks.sort_by_key(|m| m.owner);
        self.marks = marks;
    }

    /// The background and the text colour that the page gives to selected text with `::selection`. The nearest element with a rule decides.
    fn selection_colors(&mut self, text: Id, known: &mut HashMap<NodeId, Colors>) -> Colors {
        if !self.cascade.as_ref()?.knows(Pseudo::Selection) {
            return None;
        }
        let node = self.view.as_ref()?.0.boxes[text].node?;
        let chain = [node].into_iter().chain(self.doc.flat_ancestors(node)).filter(|&n| self.doc.element_name(n).is_some());
        let (mut path, mut found) = (vec![], None);
        for n in chain.collect::<Vec<_>>() {
            if let Some(c) = known.get(&n) {
                found = *c;
                break;
            }
            path.push(n);
            if let Some(own) = self.style_of(n)
                && let Some(s) = self.cascade.as_mut()?.pseudo(&self.doc, n, Pseudo::Selection, &own, &self.state)
            {
                let (back, ink) = (s.bg_color.resolve(s.color), Some(s.ink()).filter(|&c| c != own.ink()));
                // A page that changes one of the colours gives up our choice of the other one.
                if back != SELECTED || ink.is_some() {
                    found = Some((if back == SELECTED { Color { a: 0, ..back } } else { back }, ink));
                    break;
                }
            }
        }
        known.extend(path.into_iter().map(|n| (n, found)));
        found
    }

    /// Finds the text covered by the range that a script selected.
    fn settle_choice(&mut self) {
        let Some(([a, b], back)) = self.chosen.take() else { return };
        let Some((tree, _)) = &self.view else { return };
        let texts: HashMap<NodeId, Id> = self.texts().into_iter().filter_map(|t| Some((tree.boxes[t].node?, t))).collect();
        // The first node behind a place between the children of an element.
        let behind = |(n, i): (NodeId, usize)| match self.doc.text(n) {
            Some(_) => Some(n),
            None => self.doc.children(n).nth(i).or_else(|| [n].into_iter().chain(self.doc.ancestors(n)).find_map(|n| self.doc.next(n))),
        };
        let (from, to) = (behind(a), behind(b));
        let (mut inside, mut ends) = (false, None);
        for n in self.doc.descendants(NodeId::ROOT) {
            inside |= Some(n) == from;
            let last = Some(n) == to;
            if last && n != b.0 {
                break;
            }
            if let Some(&t) = texts.get(&n).filter(|_| inside) {
                let shown = text_of(tree, t);
                let at = |i: usize| self.doc.text(n).map_or(0, |d| carry(d, byte_of(d, i), shown));
                let start = if n == a.0 { at(a.1) } else { 0 };
                let end = Pos { node: n, at: if n == b.0 { at(b.1) } else { shown.len() } };
                ends = Some((ends.map_or(Pos { node: n, at: start }, |e: (Pos, Pos)| e.0), end));
            }
            if last {
                break;
            }
        }
        self.selection = ends.filter(|e| e.0 != e.1).map(|(a, b)| if back { (b, a) } else { (a, b) });
        (self.shared, self.heard) = (self.selection, self.selection);
    }

    /// The selection made by the user, as places in the document, when scripts don't know it yet.
    pub(crate) fn unshared(&mut self) -> Option<Option<[(NodeId, usize); 2]>> {
        if self.chosen.is_some() || self.selection == self.shared {
            return None;
        }
        self.shared = self.selection;
        let (tree, _) = self.view.as_ref()?;
        let texts = self.texts();
        let place = |p: Pos| {
            let (t, data) = (texts.iter().find(|&&t| tree.boxes[t].node == Some(p.node))?, self.doc.text(p.node)?);
            let shown = text_of(tree, *t);
            Some((p.node, data[..carry(shown, p.at.min(shown.len()), data)].encode_utf16().count()))
        };
        Some(self.selection.and_then(|(a, b)| Some([place(a)?, place(b)?])))
    }

    /// Prostokąt miejsca w pudełku tekstu i jego kontener wierszy.
    pub(crate) fn spot(&self, owner: Id, at: u32) -> Option<(Rect, Id)> {
        let (tree, _) = self.view.as_ref()?;
        let lines = tree.boxes.iter().enumerate().flat_map(|(i, b)| b.lines.iter().map(move |l| (i, l)));
        let ends = |runs: &[Run]| clusters(runs).map(|(a, b)| (a as u32, b as u32));
        let mut after = None;
        for (i, l) in lines {
            for f in &l.frags {
                let Frag::Text { owner: o, x, runs, .. } = f else { continue };
                let Some((start, end)) = ends(runs).filter(|_| *o == owner) else { continue };
                let here = Some((Rect::from(tree.turn(i).rect((x + x_at(runs, at as usize), l.y, 1.0, l.h))), i));
                if at <= end {
                    // Miejsce między wierszami, np. po usuniętej spacji, należy do końca poprzedniego.
                    return if at < start && after.is_some() { after } else { here };
                }
                after = here;
            }
        }
        after
    }

    /// Przesuwa koniec zaznaczenia strony klawiaturą.
    pub(crate) fn extend_selection(&mut self, step: Step, rows: isize) -> Option<()> {
        let (from, end) = self.selection?;
        let (texts, (tree, list)) = (self.texts(), self.view.as_ref()?);
        let i = texts.iter().position(|&t| tree.boxes[t].node == Some(end.node))?;
        let text = text_of(tree, texts[i]);
        let to = if rows != 0 {
            let (r, container) = self.spot(texts[i], end.at as u32)?;
            let t = list.clips[list.clip_of_lines(container) as usize].total;
            let flow = tree.flow_of(container);
            let step = |line: f32| flow.point((0.0, rows as f32 * line));
            let (x, y) = if flow.swap { ((r.x0 + r.x1) / 2.0 + step(r.w()).0, r.y0) } else { (r.x0, (r.y0 + r.y1) / 2.0 + step(r.h()).1) };
            self.pos_at((x + t.0 - self.scroll.0, y + t.1 - self.scroll.1))?
        } else {
            let mut e = Edit::new(text.to_owned(), true, None);
            e.go(end.at, false);
            e.step(step, false);
            let back = matches!(step, Step::Left | Step::WordLeft);
            if e.caret() != end.at {
                Pos { at: e.caret(), ..end }
            } else {
                // Na skraju pudełka przechodzimy o krok w sąsiednim.
                let next = *texts.get(if back { i.checked_sub(1)? } else { i + 1 })?;
                let mut e = Edit::new(text_of(tree, next).to_owned(), true, None);
                e.go(if back { usize::MAX } else { 0 }, false);
                e.step(step, false);
                Pos { node: tree.boxes[next].node?, at: e.caret() }
            }
        };
        self.selection = Some((from, to));
        Some(())
    }

    // --- Położenie elementów ---

    /// Prostokąt elementu we współrzędnych układu i obszar przewijania, w którym leży.
    pub(crate) fn rect(&self, n: NodeId) -> Option<(Rect, u32)> {
        let (tree, list) = self.view.as_ref()?;
        let nodes = [n].into_iter().chain(self.doc.descendants(n));
        // Pusty element, np. kotwica, nie ma pudełka: bierzemy pierwsze, które je ma, albo rodzica.
        let id = nodes.chain(self.doc.flat_ancestors(n)).find_map(|n| tree.box_of(n))?;
        let b = &tree.boxes[id];
        if !matches!(b.kind, Kind::Inline | Kind::Break) {
            return Some((Rect::new(b.x, b.y, b.w, b.h), list.clip_of(id)));
        }
        let mut inside = vec![id];
        let mut i = 0;
        while i < inside.len() {
            inside.extend(&tree.boxes[inside[i]].children);
            i += 1;
        }
        let parts = tree.boxes.iter().enumerate().flat_map(|(c, b)| b.lines.iter().map(move |l| (c, l))).flat_map(|(c, l)| l.frags.iter().map(move |f| (c, l, f)));
        let found = parts.filter_map(|(c, l, f)| match f {
            Frag::Text { owner, x, w, .. } if inside.contains(owner) => Some((Rect::from(tree.turn(c).rect((*x, l.y, *w, l.h))), c)),
            Frag::Box { owner, x, y, w, h, .. } if *owner == id => Some((tree.turn(c).rect((*x, *y, *w, *h)).into(), c)),
            _ => None,
        });
        let (r, c) = found.reduce(|(a, c), (b, _)| (Rect { x0: a.x0.min(b.x0), y0: a.y0.min(b.y0), x1: a.x1.max(b.x1), y1: a.y1.max(b.y1) }, c))?;
        Some((r, list.stuck.get(&id).copied().unwrap_or_else(|| list.clip_of(c))))
    }

    /// Prostokąt elementu w oknie strony, z uwzględnieniem przewinięcia.
    pub fn window_rect(&self, n: NodeId) -> Option<Rect> {
        let (r, clip) = self.rect(n)?;
        let t = self.view.as_ref()?.1.clips[clip as usize].total;
        let (dx, dy) = (t.0 - self.scroll.0, t.1 - self.scroll.1);
        Some(Rect { x0: r.x0 + dx, x1: r.x1 + dx, y0: r.y0 + dy, y1: r.y1 + dy })
    }

    /// Przewija stronę i pudełka na niej tak, by element albo kursor w nim był widoczny.
    pub(crate) fn show(&mut self, n: NodeId, fonts: &Fonts) {
        if let Some((_, r)) = self.edit.is_some().then(|| self.caret(fonts)).flatten()
            && let Some(id) = self.rows(n).map(|r| r.id)
            && let Some((_, list)) = &self.view
        {
            let clip = list.clip_of_lines(id);
            self.bring(clip, r, [Fit::Near(0.0); 2]);
        }
        self.bring_node(n, [Fit::Near(0.0), Fit::Near(12.0)]);
    }

    /// Scrolls everything around the element, so that its place in each area is the asked one.
    pub(crate) fn bring_node(&mut self, n: NodeId, fit: [Fit; 2]) {
        let Some((r, clip)) = self.rect(n) else { return };
        let own = self.view.as_ref().and_then(|(tree, _)| tree.box_of(n).map(|id| &tree.boxes[id].style.rare));
        let r = match own {
            Some(s) => {
                r.grow([s.scroll_margin_top, s.scroll_margin_right, s.scroll_margin_bottom, s.scroll_margin_left])
            }
            None => r,
        };
        self.bring(clip, r, fit);
    }

    /// Scrolls every area from `clip` up, so that the rectangle of the layout takes the asked place in each of them.
    pub(crate) fn bring(&mut self, mut clip: u32, mut r: Rect, fit: [Fit; 2]) {
        // The part of an area that `scroll-padding` leaves for what has been scrolled to. Sticky headers cover the rest.
        let port = |p: Rect, s: &Style| {
            let of = |v: &Size, base: f32| if let Size::Len(l) = v { l.resolve(base) } else { 0.0 };
            let s = &s.rare;
            p.grow([-of(&s.scroll_padding_top, p.h()), -of(&s.scroll_padding_right, p.w()), -of(&s.scroll_padding_bottom, p.h()), -of(&s.scroll_padding_left, p.w())])
        };
        let place = |r: &Rect, p: &Rect, o: (f32, f32)| (fit[0].place(o.0, (r.x0, r.x1), (p.x0, p.x1)), fit[1].place(o.1, (r.y0, r.y1), (p.y0, p.y1)));
        let Some((tree, list)) = &mut self.view else { return };
        while clip != 0 {
            let (shape, parent) = (list.clips[clip as usize].shape.rect, list.clips[clip as usize].parent);
            if let Motion::Scroll(s) = &list.clips[clip as usize].motion {
                let id = s.id;
                let to = place(&r, &port(shape, &tree.boxes[id].style), s.offset);
                list.scroll(clip as usize, to);
                if let Motion::Scroll(s) = &list.clips[clip as usize].motion {
                    r = r.grow([s.offset.1, -s.offset.0, -s.offset.1, s.offset.0]);
                    if let Some(n) = tree.boxes[id].node {
                        self.offsets.insert(n, s.offset);
                    }
                }
            }
            clip = parent;
        }
        let window = port(Rect::new(0.0, 0.0, self.size.0, self.size.1), &tree.boxes[tree.root].style);
        let to = place(&r, &window, self.scroll);
        if !self.scroll_to(to) {
            self.settle();
        }
    }
}
