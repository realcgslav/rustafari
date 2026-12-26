//! The caret in elements with `contenteditable`, and where places of the document are in the window.
//!
//! What the keys do to the tree is in `edit.js`; here is only what needs the layout.

use crate::{
    input::{Act, Key, Mods},
    marks::{Order, Spot, byte_of, carry},
    page::Page,
    text::{stem, text_of},
};
use rf_dom::NodeId;
use rf_layout::{Frag, Id, Kind, clusters, spec, stretch};
use rf_render::Rect;
use rf_script::Load;

impl Page {
    fn units(&self, n: NodeId) -> usize {
        self.doc.text(n).map_or_else(|| self.doc.children(n).count(), |t| t.encode_utf16().count())
    }

    /// The box with the lines around a node.
    fn lines_around(&self, n: NodeId) -> Option<Id> {
        let (tree, _) = self.view.as_ref()?;
        let inner = |n: NodeId| std::iter::successors(tree.box_of(n), |&id| tree.boxes[id].children.first().copied()).find(|&id| !tree.boxes[id].lines.is_empty());
        [n].into_iter().chain(self.doc.flat_ancestors(n)).find_map(inner)
    }

    /// The box with lines, the line in it and the distance along the line at which a place is.
    fn caret_line(&self, (n, i): Spot) -> Option<(Id, usize, f32)> {
        let (tree, _) = self.view.as_ref()?;
        let left = |id: Id| {
            let (b, turn) = (&tree.boxes[id], tree.turn(id));
            turn.inverse().rect((b.x, b.y, b.w, b.h)).0 + turn.back(b.border).left + turn.back(b.padding).left
        };
        if let Some(d) = self.doc.text(n) {
            let owner = tree.boxes.iter().position(|b| b.node == Some(n) && matches!(b.kind, Kind::Text(_)))?;
            let shown = text_of(tree, owner);
            let at = carry(d, byte_of(d, i), shown);
            let (id, line, x, end) = self.line_spot(owner, at as u32)?;
            // Spaces at the end of a line have no glyphs, and behind a line feed starts another line.
            let behind = shown.get(end..at).unwrap_or_default();
            return Some(match behind.rsplit_once('\n') {
                Some((lines, _)) if line + 1 < tree.boxes[id].lines.len() => (id, line + 1 + lines.matches('\n').count(), left(id)),
                _ => (id, line, x + self.fonts.as_deref().map_or(0.0, |f| f.width(behind, &spec(&tree.boxes[owner].style)))),
            });
        }
        let br = |n: NodeId| self.doc.is_html(n, "br");
        let kids: Vec<NodeId> = self.doc.children(n).filter(|&k| self.doc.text(k).is_some_and(|t| !t.is_empty()) || self.doc.element_name(k).is_some()).collect();
        // The offset counts all children, also comments and empty texts.
        let next = self.doc.children(n).skip(i).find(|k| kids.contains(k));
        let i = next.and_then(|k| kids.iter().position(|&x| x == k)).unwrap_or(kids.len());
        let end = |k: NodeId| {
            let id = tree.box_of(k);
            match id.filter(|&id| !matches!(tree.boxes[id].kind, Kind::Inline) && tree.is_inline_level(id)) {
                Some(id) => tree.boxes.iter().enumerate().find_map(|(c, b)| b.lines.iter().position(|l| l.frags.iter().any(|f| matches!(f, Frag::Atomic(a) if *a == id))).map(|l| (c, l, tree.boxes[id].x + tree.boxes[id].w))),
                None => self.caret_line((k, self.units(k))),
            }
        };
        let start = |k: NodeId| if br(k) { None } else { self.caret_line((k, 0)) };
        match (kids.get(i), i.checked_sub(1).map(|p| kids[p])) {
            // Behind the last `<br>` there is no line, so the caret stays before it.
            (None, Some(last)) if br(last) => self.caret_line((n, self.doc.children(n).position(|k| k == last)?)),
            (None, Some(last)) => end(last),
            (Some(&k), Some(before)) if br(k) && br(before) => {
                let (id, line, _) = self.caret_line((n, self.doc.children(n).position(|k| k == before)?))?;
                Some((id, (line + 1).min(tree.boxes[id].lines.len() - 1), left(id)))
            }
            (Some(&k), Some(before)) if br(k) => end(before),
            (Some(&k), None) if br(k) => self.lines_around(n).map(|id| (id, 0, left(id))),
            (Some(&k), before) => start(k).or_else(|| if before.is_some_and(br) { None } else { before.and_then(end) }),
            (None, None) => self.lines_around(n).filter(|_| tree.box_of(n).is_some_and(|id| matches!(tree.boxes[id].kind, Kind::Inline))).map(|id| (id, 0, left(id))),
        }
    }

    /// The caret in a place, in the coordinates of the layout, and the box whose lines it stands in.
    pub(crate) fn caret_rect(&self, at: Spot) -> Option<(Id, Rect)> {
        let (tree, _) = self.view.as_ref()?;
        if let Some((id, line, x)) = self.caret_line(at) {
            let l = tree.boxes[id].lines.get(line)?;
            let owner = tree.boxes.iter().position(|b| b.node == Some(at.0) && matches!(b.kind, Kind::Text(_)));
            let (y, h) = self.fonts.as_deref().map_or((l.y, l.h), |f| stem(tree, f, id, l, owner.unwrap_or(id)));
            return Some((id, tree.turn(id).rect((x, y, 1.0, h)).into()));
        }
        // An empty element has no line, so the caret stands where the first one would be.
        if self.doc.text(at.0).is_some() {
            return None;
        }
        let id = tree.box_of(at.0)?;
        let b = &tree.boxes[id];
        Some((id, Rect::new(b.x + b.border.left + b.padding.left, b.y + b.border.top + b.padding.top, 1.0, b.style.font_size * 1.2)))
    }

    /// The same in the window: x, y and height.
    pub(crate) fn caret_box(&self, at: Spot) -> Option<[f32; 3]> {
        let (id, r) = self.caret_rect(at)?;
        let (dx, dy) = self.slide_of(id)?;
        Some([r.x0 + dx, r.y0 + dy, r.h()])
    }

    /// How far the lines of a box are in the window from where the layout put them.
    fn slide_of(&self, id: Id) -> Option<(f32, f32)> {
        let (tree, list) = self.view.as_ref()?;
        let t = list.clips[list.clip_of_lines(tree, id) as usize].total;
        Some((t.0 - self.scroll.0, t.1 - self.scroll.1))
    }

    /// The place nearest to a point of the window: in the given element, or in what lies under the point.
    pub(crate) fn place_near(&mut self, at: (f32, f32), inside: Option<NodeId>) -> Option<Spot> {
        let Some(host) = inside else {
            let text = self.pos_at(at).and_then(|p| self.spot_of(p));
            return if text.is_some() { text } else { Some((self.node_at(at)?, 0)) };
        };
        let (tree, _) = self.view.as_ref()?;
        let start = tree.box_of(host)?;
        let (dx, dy) = self.slide_of(start)?;
        let point = (at.0 - dx, at.1 - dy);
        let mut best = self.nearest_text(start, point).and_then(|(d, p)| Some((d, self.spot_of(p)?)));
        // Lines without text belong to their `<br>`.
        for n in self.doc.descendants(host).filter(|&n| self.doc.is_html(n, "br")) {
            let up = self.doc.parent(n)?;
            let spot = (up, self.doc.children(up).position(|k| k == n)?);
            let Some((id, line, x)) = self.caret_line(spot) else { continue };
            let l = &tree.boxes[id].lines[line];
            if l.frags.iter().any(|f| matches!(f, Frag::Text { runs, .. } if clusters(runs).is_some())) {
                continue;
            }
            let (px, py) = tree.turn(id).inverse().point(point);
            let d = ((l.y - py).max(py - l.y - l.h).max(0.0), (px - x).abs());
            if best.is_none_or(|b| d < b.0) {
                best = Some((d, spot));
            }
        }
        Some(best.map_or((host, 0), |b| b.1))
    }

    /// The rectangles of the text between two places, in the window.
    pub(crate) fn range_boxes(&self, ends: [Spot; 2]) -> Vec<[f32; 4]> {
        let Some((tree, _)) = &self.view else { return vec![] };
        let mut out = vec![];
        for (_, (owner, r)) in Order::new(self, tree).pieces(self, tree, ends) {
            for (id, b) in tree.boxes.iter().enumerate().filter(|(_, b)| !b.lines.is_empty()) {
                for l in &b.lines {
                    for f in &l.frags {
                        let Frag::Text { owner: o, x, w, runs, .. } = f else { continue };
                        let Some((from, to)) = stretch(runs, *w, r.start, r.end).filter(|_| *o == owner) else { continue };
                        let (Some(slide), (x, y, w, h)) = (self.slide_of(id), tree.turn(id).rect((x + from, l.y, to - from, l.h))) else { continue };
                        out.push([x + slide.0, y + slide.1, w, h]);
                    }
                }
            }
        }
        out
    }

    /// The element with `contenteditable` in which the user writes now.
    pub(crate) fn writes_in(&self) -> Option<NodeId> {
        self.state.focus.filter(|&n| self.doc.control(n).is_none() && self.doc.editing_host(n) == Some(n))
    }

    /// An element in which one starts to write gets the caret at its beginning, unless it already has it.
    pub(crate) fn enter_host(&mut self) {
        if let Some(h) = self.writes_in()
            && self.marked.caret.is_none_or(|c| self.doc.editing_host(c.0) != Some(h))
        {
            (self.selection, self.marked.caret) = (None, Some((h, 0)));
        }
    }

    /// A key in such an element. `None` when it has nothing to do with writing.
    pub(crate) fn key_in_host(&mut self, key: &Key, mods: Mods) -> Option<Act> {
        let word = mods.ctrl;
        let (kind, data) = match key {
            _ if mods.alt => return None,
            Key::Text(t) if mods.ctrl => match t.as_str() {
                "a" => ("selectAll", ""),
                "b" => ("formatBold", ""),
                "i" => ("formatItalic", ""),
                "u" => ("formatUnderline", ""),
                "z" => (if mods.shift { "historyRedo" } else { "historyUndo" }, ""),
                "y" => ("historyRedo", ""),
                _ => return None,
            },
            Key::Text(t) => ("insertText", t.as_str()),
            Key::Enter => (if mods.shift { "insertLineBreak" } else { "insertParagraph" }, ""),
            Key::Backspace => (if word { "deleteWordBackward" } else { "deleteContentBackward" }, ""),
            Key::Delete => (if word { "deleteWordForward" } else { "deleteContentForward" }, ""),
            Key::Left => ("move", "left"),
            Key::Right => ("move", "right"),
            Key::Up => ("move", "up"),
            Key::Down => ("move", "down"),
            Key::Home => ("move", "start"),
            Key::End => ("move", "end"),
            _ => return None,
        };
        self.edit_host(kind, data, mods.shift, word);
        Some(Act::Done)
    }

    pub(crate) fn edit_host(&mut self, kind: &str, data: &str, extend: bool, far: bool) {
        self.script(|r| r.edit(kind, data, extend, far));
        self.blink = true;
        self.reveal = self.writes_in();
        self.repaint = true;
    }

    /// Tells the page about `copy`, `cut` or `paste`: whether the page stopped it, and what it has put there instead.
    pub fn carry(&mut self, kind: &str, load: &Load) -> (bool, Load) {
        if let Some(done) = self.in_focus(|p| p.carry(kind, load)) {
            return done;
        }
        self.gesture(false);
        self.script(|r| if r.wants(kind) { r.carry(kind, load) } else { None }).flatten().unwrap_or_default()
    }
}
