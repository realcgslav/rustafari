//! Ruch strony między klatkami: przesuwa czas, podmienia style w gotowym układzie i mówi, kiedy znów się obudzić.

use super::Page;
use rf_css::{
    Style,
    cascade::Known,
    motion::{Handle, Place},
    style::Size,
    timeline::{Line, Of, Reading, View},
};
use rf_dom::{FastMap, NodeId};
use rf_layout::{Id, Kind};
use rf_render::{Motion, Rect, roaming};
use rf_script::Note;
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

/// Letters stick out of their lines a little, and rounding moves edges.
const SLACK: f32 = 100.0;

/// Zegar strony bez skryptów. Ze skryptami czas podaje ich środowisko, żeby zgadzał się z `performance.now()`.
pub(super) struct Clock {
    start: Instant,
    /// O ile milisekund przesunął czas zrzut strony.
    ahead: f64,
    /// Whose boxes in the present layout the time moves.
    pub(super) moving: rf_layout::Moving,
    /// Something has scrolled that may move an animation.
    pub(super) adrift: bool,
    /// How far those boxes get, for one `Motion::era`. `None`: nobody knows.
    ways: RefCell<((u64, u32), FastMap<Place, Option<Vec<(Id, Rect)>>>)>,
}

impl Default for Clock {
    fn default() -> Clock {
        Clock { start: Instant::now(), ahead: 0.0, moving: Default::default(), adrift: false, ways: Default::default() }
    }
}

impl Page {
    fn clock(&self) -> f64 {
        let scripted = self.live.as_ref().and_then(|l| l.clock());
        scripted.unwrap_or_else(|| self.clock.start.elapsed().as_secs_f64() * 1e3 + self.clock.ahead)
    }

    /// Za ile obraz, także widocznej ramki, zmieni się od samego upływu czasu. `None`, gdy nic się nie rusza.
    pub fn moves_in(&self) -> Option<Duration> {
        let kids = self.seen().into_iter().filter_map(|k| k.peek(Page::own_move));
        kids.chain(self.own_move()).min()
    }

    fn own_move(&self) -> Option<Duration> {
        self.rest_unseen();
        let m = self.motion.borrow();
        let wait = if m.has_events() || self.clock.adrift { 0.0 } else { m.next()? - self.clock() };
        // Bardzo odległą chwilę i tak poprzedzi jakieś inne przebudzenie.
        Some(Duration::from_secs_f64(wait.clamp(0.0, 1e7) / 1e3))
    }

    /// Finds the motion that doesn't get into the window. Drawing it would keep the processor busy for nothing.
    fn rest_unseen(&self) {
        let m = &mut *self.motion.borrow_mut();
        let running: Vec<Place> = m.running().copied().collect();
        m.away.clear();
        // Fingers that zoom out show more than the window.
        let Some((tree, list)) = self.view.as_ref().filter(|_| !running.is_empty() && self.loupe.is_none() && !self.dirty) else { return };
        let mut ways = self.clock.ways.borrow_mut();
        if ways.0 != m.era() {
            *ways = (m.era(), FastMap::default());
        }
        for p in running {
            let Some(ids) = self.clock.moving.get(&p) else { continue };
            let way = ways.1.entry(p).or_insert_with(|| {
                let looks = m.looks(&p)?;
                let boxes = ids.iter().filter(|&&i| !matches!(tree.boxes[i].kind, Kind::Text(_)));
                boxes.map(|&i| Some((i, roaming(tree, i, &looks)?))).collect()
            });
            let out = |&(id, r): &(Id, Rect)| {
                let r = list.placed(tree, id, r, self.scroll);
                let far = |from: f32, to: f32, size: f32| to < -SLACK || from > size + SLACK;
                !list.is_carried(tree, id) && (far(r.x0, r.x1, self.size.0) || far(r.y0, r.y1, self.size.1))
            };
            if way.as_ref().is_some_and(|w| !w.is_empty() && w.iter().all(out)) {
                m.away.insert(p);
            }
        }
    }

    /// Czy trwa ruch, na którego koniec warto poczekać ze zrzutem.
    pub(super) fn settling(&self, within: Duration) -> bool {
        let own = |p: &Page| p.resting(within).is_some();
        own(self) || self.any_kid(own)
    }

    /// Za ile milisekund skończy się taki ruch na samej stronie.
    fn resting(&self, within: Duration) -> Option<f64> {
        self.motion.borrow().rest(within.as_secs_f64() * 1e3)
    }

    /// Przesuwa stronę i ramki bez skryptów na koniec skończonych animacji.
    pub(super) fn skip(&mut self, within: Duration) {
        self.each_kid(|p| p.skip(within));
        for _ in 0..4 {
            if self.live.is_some() {
                break;
            }
            let Some(rest) = self.resting(within) else { break };
            self.clock.ahead += rest;
            self.animate();
        }
    }

    /// Przesuwa ruch do bieżącej chwili.
    pub(super) fn animate(&mut self) {
        self.advance();
        self.follow();
        // This frame tells the scripts about all of it.
        self.motion.borrow_mut().stirred();
        let events = self.motion.borrow_mut().take_events();
        if let Some(l) = &mut self.live {
            l.notes.extend(events.into_iter().map(Note::Motion));
        }
    }

    /// Brings animations that run with scrolling to where the page is now. Usually nothing but the paint commands changes.
    pub(super) fn follow(&mut self) {
        self.clock.adrift = false;
        let motion: Handle = self.motion.clone();
        if !motion.borrow().led() || self.view.is_none() {
            return;
        }
        let changes = motion.borrow_mut().follow(&self.doc, |at, style, line| self.reading(at, style, line));
        self.shift(changes);
    }

    /// Where the timeline of an element is. `None` when it has no box or nothing to follow.
    fn reading(&self, at: Place, style: Option<&Rc<Style>>, line: &Line) -> Option<Reading> {
        self.timeline_at(at, style, line).map(|t| t.0)
    }

    /// The same with the element that scrolls: the root of the document for the window.
    pub(super) fn timeline_at(&self, (n, pseudo): Place, style: Option<&Rc<Style>>, line: &Line) -> Option<(Reading, NodeId)> {
        let (tree, list) = self.view.as_ref()?;
        let top = self.doc.parent(n) == Some(NodeId::ROOT) && pseudo.is_none();
        // A pseudo-element is known only by its style.
        let id = || match pseudo {
            None => self.known_box(n),
            Some(_) => style.zip(self.known_box(n)).and_then(|(s, up)| {
                let same = |b: &Rc<Style>| Rc::ptr_eq(b, s) || **b == Style { display: b.display, ..(**s).clone() };
                tree.descendants(up).into_iter().find(|&i| tree.boxes[i].node.is_none() && same(&tree.boxes[i].style))
            }),
        };
        let around = || id().map(|id| list.scroller_of(tree, id) as usize);
        let (clip, axis) = match line {
            Line::Scroll(Of::Root, axis) => (0, axis),
            Line::Scroll(Of::Me, axis) if top => (0, axis),
            Line::Scroll(Of::Me, axis) if pseudo.is_some() => (id().and_then(|id| list.clips.iter().position(|c| matches!(&c.motion, Motion::Scroll(s) if s.id == id)))?, axis),
            Line::Scroll(Of::Me, axis) => (self.scroller_of(n)?, axis),
            Line::Scroll(Of::Nearest, axis) | Line::View(axis, _) => (around()?, axis),
            _ => return None,
        };
        let (host, port, at, room, back) = match &list.clips[clip].motion {
            Motion::Scroll(s) => (s.id, list.clips[clip].shape.rect, s.offset, list.room(clip), s.back),
            _ => (tree.root, Rect::new(0.0, 0.0, self.size.0, self.size.1), self.scroll, self.window_room(), tree.back),
        };
        let style = &tree.boxes[host].style;
        let across = axis.across(style.writing_mode.vertical());
        let pick = |x: f32, y: f32| if across { x } else { y };
        let back = if across { back.0 } else { back.1 };
        let room = if across { room[0] } else { room[1] };
        let (from, to) = (pick(port.x0, port.y0), pick(port.x1, port.y1));
        let view = match line {
            Line::View(_, insets) => {
                let r = match pseudo {
                    None => self.rect(n)?.0,
                    Some(_) => id().map(|i| &tree.boxes[i]).map(|b| Rect::new(b.x, b.y, b.w, b.h))?,
                };
                let (a, b) = (pick(r.x0, r.y0), pick(r.x1, r.y1));
                let mut stuck = id().map_or(Vec::new(), |i| list.sticks(tree, i, &port, across));
                if back {
                    stuck.iter_mut().for_each(|m| *m = (-m.0, -m.1));
                }
                let port = to - from;
                let s = &style.rare;
                let pads = if across { [&s.scroll_padding_left, &s.scroll_padding_right] } else { [&s.scroll_padding_top, &s.scroll_padding_bottom] };
                let turned = |i: usize| if back { 1 - i } else { i };
                let inset = |i: usize| match (&insets[i], pads[turned(i)]) {
                    (Some(l), _) | (None, Size::Len(l)) => l.resolve(port),
                    _ => 0.0,
                };
                Some(View { start: if back { to - b } else { a - from }, size: b - a, port, insets: [inset(0), inset(1)], stuck })
            }
            _ => None,
        };
        let source = if clip == 0 { NodeId::ROOT } else { tree.boxes[host].node.unwrap_or(n) };
        Some((Reading { at: pick(at.0, at.1).abs(), room: room.1 - room.0, view }, source))
    }

    /// The same, but the events wait for the next frame.
    pub(super) fn advance(&mut self) {
        let now = self.clock();
        let changes = self.motion.borrow_mut().tick(now);
        self.shift(changes);
    }

    /// Podmienia style w układzie. Zmiana, która rusza układ albo potomków, idzie zwykłą drogą.
    /// Same przekształcenia, przezroczystość i filtry trafiają od razu do gotowej listy poleceń.
    fn shift(&mut self, changes: Vec<rf_css::motion::Change>) {
        if changes.is_empty() || self.dirty {
            return;
        }
        // This frame needs the paint commands anyway, and a list without them would have to be built again.
        if self.live.is_some() && !self.behind() {
            self.completed();
        }
        let Some((tree, list)) = &mut self.view else { return };
        let (left, done) = rf_layout::swap(tree, &changes, &mut self.clock.moving);
        left.iter().for_each(|n| self.known.get_mut(n).into_iter().for_each(Known::expire));
        self.soft.0.extend(left);
        if done.is_empty() {
            return;
        }
        done.iter().map(|(i, _)| &changes[*i]).for_each(|c| c.new.iter().for_each(|new| list.restyled(&c.old, new)));
        let light = |c: &rf_css::motion::Change| c.new.as_ref().is_some_and(|new| c.old.same_inside(new));
        // A page can have both kinds at once, and one box that turns must not cost a new list for a hundred that shine.
        let (groups, inks): (Vec<_>, Vec<_>) = done.into_iter().partition(|(i, _)| light(&changes[*i]));
        let ids: Vec<_> = groups.into_iter().map(|g| g.1).collect();
        let inks: Vec<_> = inks.into_iter().map(|(i, id)| (id, changes[i].old.clone())).collect();
        if !self.repaint && (ids.is_empty() || list.retouch(tree, &ids)) && (inks.is_empty() || self.fonts.as_ref().is_some_and(|f| list.recolor(tree, f, &inks))) {
            self.touched = true;
            self.restyled();
        } else {
            self.repaint = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page::live::Live;
    use crate::{Frame, Glyphs, Key, Loader, Mods};
    use rf_net::Url;
    use rf_text::Fonts;

    const SIZE: (f32, f32) = (500.0, 400.0);

    fn page(html: &str) -> Page {
        Page::from_html(Url::parse("https://a.pl/").unwrap(), html)
    }

    fn scripted(html: &str, loader: &Loader) -> Page {
        let mut p = page("");
        p.rooted(loader);
        p.start(html, false, Live::new(loader, String::new(), None));
        p
    }

    /// The page painted whole, from a display list built again when `anew`.
    fn whole(p: &mut Page, fonts: &Fonts, anew: bool) -> Frame {
        if anew {
            p.view.as_mut().unwrap().1 = rf_render::arrange(&p.view.as_ref().unwrap().0);
            p.repaint = true;
            p.update(SIZE, fonts, None);
        }
        let mut f = Frame::new(SIZE.0 as usize, SIZE.1 as usize);
        p.paint(1.0, fonts, &mut Glyphs::default(), &mut f, None);
        f
    }

    fn differing(a: &Frame, b: &Frame) -> usize {
        a.px.iter().zip(&b.px).filter(|(a, b)| a != b).count()
    }

    /// Runs the page frame by frame and compares the picture put together from patches with one painted anew.
    /// Returns the number of frames in which patches were enough.
    fn same(html: &str) -> usize {
        let (mut p, fonts, mut glyphs) = (page(html), Fonts::system(), Glyphs::default());
        let mut frame = Frame::new(SIZE.0 as usize, SIZE.1 as usize);
        let mut parts = 0;
        for step in 0..14 {
            p.clock.ahead += 71.0;
            p.frame();
            if step == 9 {
                p.scroll_to((0.0, 60.0));
            }
            p.update(SIZE, &fonts, None);
            p.paint(1.0, &fonts, &mut glyphs, &mut frame, None);
            parts += frame.fresh.is_some() as usize;
            for anew in [false, step % 3 == 2] {
                assert_eq!(differing(&frame, &whole(&mut p, &fonts, anew)), 0, "frame {step}, list built again: {anew}: {html}");
            }
        }
        parts
    }

    /// Placeholders of content that isn't there yet are often a hundred, mostly far below the window.
    #[test]
    fn a_sliding_background_needs_no_new_list() {
        let (mut p, fonts) = (page("<!doctype html><style>@keyframes s { to { background-position: -100% 0 } } p { background: linear-gradient(90deg, #eee 25%, #888 50%, #eee 75%) 100% 0 / 200% 100%; animation: s 1s infinite } @keyframes t { to { transform: rotate(1turn) } } b { display: block; animation: t 1s infinite } p::first-line { color: red }</style><svg width=0 height=0><clipPath id=c><circle r=9 /></clipPath></svg><u style='clip-path: url(#c)'>u</u><b>t</b><p>a<p>b<div style='height: 2000px'></div><p>c"), Fonts::system());
        p.update(SIZE, &fonts, None);
        let mut moved = 0;
        for _ in 0..6 {
            p.clock.ahead += 71.0;
            moved += p.frame() as usize;
            assert!(!p.repaint);
            p.update(SIZE, &fonts, None);
        }
        assert!(moved >= 5, "{moved}");
    }

    /// A script that asks for a place makes a layout without paint commands. What moves mustn't take that for a reason to begin again.
    #[test]
    fn motion_after_a_forced_layout_needs_no_second_one() {
        let (fonts, loader) = (Fonts::system(), Loader::new(|| {}));
        let mut p = scripted("<!doctype html><style>@keyframes t { to { transform: rotate(1turn) scale(2) } } i { display: block; width: 40px; height: 20px; background: #48c; animation: t 1s infinite }</style><i>a</i><p id=q>b</p><script></script>", &loader);
        p.run(SIZE, &fonts, &loader);
        for step in 1..5 {
            p.eval(&format!("q.style.marginTop = '{step}px'; q.offsetTop")).unwrap();
            std::thread::sleep(Duration::from_millis(20));
            assert!(p.frame() && !p.behind(), "{step}");
            p.update(SIZE, &fonts, Some(&loader));
            assert_eq!(differing(&whole(&mut p, &fonts, false), &whole(&mut p, &fonts, true)), 0, "{step}");
        }
    }

    #[test]
    fn klatka_z_kawalkow_jest_taka_jak_cala() {
        const STYLE: &str = "<!doctype html><style>
            @keyframes turn { to { transform: rotate(360deg) } }
            @keyframes fade { 50% { opacity: .2 } }
            @keyframes glow { 50% { background: #f80; box-shadow: 0 0 9px red } }
            @keyframes blur { 50% { filter: blur(4px) } }
            @keyframes away { to { translate: 0 700px } }
            @keyframes slide { from { background-position: 200% 0 } to { background-position: -100% 3px } }
            @keyframes swell { from { background-size: 20px 10px } to { background-size: 50% 100% } }
            @keyframes grow { to { width: 90px } }
            @keyframes tint { from { color: red; background: #ff08; border-color: lime } to { color: blue; background: #0f0; border-color: #0000 } }
            i { display: block; width: 40px; height: 20px; margin: 5px; background: #48c; animation: 1s infinite }</style>
            <p>Zażółć gęślą jaźń</p>";
        let few = |body: &str| same(&format!("{STYLE}{body}<div style='height: 900px'>dalej</div>"));
        assert!(few("<i style='animation-name: turn'>a</i><p>tekst</p><i style='animation-name: fade'>b</i>") > 10);
        assert!(few("<i style='animation-name: glow'>a</i>") > 10);
        assert!(few("<i style='animation-name: blur'>a</i><i style='animation-name: away'>b</i>") > 10);
        assert!(few("<i style='animation-name: grow'>a</i>") > 10);
        // What moves inside a clip or a mask from the document isn't a box, and has to be seen all the same.
        few("<style>@keyframes r { to { r: 5px } } circle { animation: r 1s infinite }</style><svg width=0 height=0><clipPath id=c><circle r=30 /></clipPath></svg><i style='clip-path: url(#c); animation-name: tint'>a</i>");
        for ground in ["", "background-size: 200% 100%", "border: 3px solid; background-origin: border-box", "background-repeat: no-repeat", "background-attachment: fixed", "background-clip: text", "background-image: linear-gradient(red, blue), linear-gradient(90deg, lime, #0000)"] {
            for name in ["slide", "swell", "slide, tint"] {
                few(&format!("<i style='background: linear-gradient(90deg, #eee 25%, #888 50%, #eee 75%); {ground}; animation-name: {name}'>a</i>"));
            }
        }
        for style in ["", "border: 2px solid; border-radius: 6px", "text-decoration: underline wavy", "display: inline; border: 1px solid", "display: list-item", "text-shadow: 1px 1px", "outline: 2px solid", "opacity: .5", "background-clip: text"] {
            assert!(few(&format!("<i style='animation-name: tint; {style}'>some <b>bold</b> text</i>")) > 8, "{style}");
        }
        // Grupa w grupie, zaokrąglone przycinanie i rozmyte tło nad ruchem.
        few("<div style='opacity: .7'><i style='animation-name: turn'>a</i>tekst</div>");
        few("<div style='overflow: hidden; border-radius: 9px; width: 60px'><i style='animation-name: turn; width: 90px'>a</i></div>");
        few("<i style='animation-name: turn'>a</i><div style='backdrop-filter: blur(3px); position: fixed; left: 0; top: 60px; width: 90px; height: 30px'></div>");
        few("<div style='perspective: 200px'><i style='animation-name: turn; rotate: x 40deg'>a</i></div>");
        // Columns and depth elsewhere on the page don't matter, inside them the list has to be built again.
        let columns = "<div style='columns: 2; height: 30px'>some text <i style='WHAT'>a</i> and more text</div>";
        let space = "<div style='perspective: 200px'><div style='transform-style: preserve-3d; rotate: y 30deg'><i style='WHAT'>a</i><b><i style='WHAT'>b</i></b></div></div>";
        for far in [columns, space] {
            let name = format!("{far}<i style='animation-name: turn'>a</i>").replace("WHAT", "animation: none");
            assert!(few(&name) > 10, "{name}");
            for motion in ["turn", "fade", "away"] {
                few(&far.replace("WHAT", &format!("animation-name: {motion}")));
                few(&far.replace("WHAT", &format!("animation-name: {motion}; backface-visibility: hidden")));
            }
        }
    }

    #[test]
    fn sam_obrot_nie_buduje_listy_od_nowa() {
        let fonts = Fonts::system();
        for (name, light) in [("transform: rotate(1turn)", true), ("opacity: 0", true), ("filter: blur(9px)", true), ("color: red", true), ("background: red", false), ("box-shadow: 0 0 9px red", false), ("width: 9px", false)] {
            let mut p = page(&format!("<style>@keyframes a {{ to {{ {name} }} }} div {{ animation: a 1s infinite }}</style><div>a</div><p style='columns: 2'>b c</p><p style='rotate: x 9deg'>d</p>"));
            // The time of an animation runs from the first frame after its layout.
            p.update(SIZE, &fonts, None);
            p.frame();
            p.update(SIZE, &fonts, None);
            p.clock.ahead += 300.0;
            assert!(p.frame(), "{name}: obraz się zmienił");
            assert_eq!(!p.outdated(), light, "{name}");
        }
    }

    /// New colours and lines written into the finished list look like a list built from scratch, also in a picture put together from patches.
    #[test]
    fn recolored_list() {
        let (fonts, loader) = (Fonts::system(), Loader::new(|| {}));
        // Without joining trees fewer changes are known to be only colours.
        for (lead, least, patched) in [("", 90, 250), ("#f::first-line { color: green }", 60, 200), ("#f { writing-mode: vertical-rl }", 60, 200)] {
            let mut p = scripted(
                &format!("<!doctype html><style>div, td {{ border: 1px solid; background: #eee }} .r {{ color: red }} .g {{ background: #0a0 }} .b {{ border-color: blue }} .n {{ background: none }} .s {{ box-shadow: 0 0 5px }} .w {{ width: 90px }}
                    a {{ text-decoration: none }} .l {{ text-decoration: underline }} .d {{ text-decoration: overline double red; text-underline-offset: 4px }} .t {{ text-decoration: line-through }} .v {{ text-decoration: underline wavy }}
                    #q {{ overflow: auto; height: 40px; width: 200px }}
                    {lead} .r #i {{ color: blue }} .r path {{ fill: red }}</style>
                    <div id=a>some <a href=x id=k>link <b>bold <i>italic</i></b></a> <u>line <i id=i>inside</i></u></div><ul id=l><li>item<li>item</ul><table id=t><tr id=r><td>1<td>2</table><p id=f>first line</p>
                    <div id=q>before <span style='opacity: .5'>half <a id=m href=x>a link in a group</a></span><p>and more text<p>below</div>
                    <p id=o>with <a href=x>icon <svg width=20 height=20 style='background: #ff0'><use href=#h /></svg></a></p><div id=v><svg width=20 height=20 id=z><path id=h fill=currentColor d='M0 0h20v20z'/></svg><input value=x><button>b</button><input type=checkbox id=c></div><script></script>"),
                &loader,
            );
            p.run(SIZE, &fonts, &loader);
            let (mut frame, mut glyphs) = (Frame::new(SIZE.0 as usize, SIZE.1 as usize), Glyphs::default());
            let (mut kept, mut parts) = (0, 0);
            for id in ["a", "k", "m", "i", "l", "t", "r", "f", "o", "v", "z", "document.body", "k", "m"] {
                for class in ["r", "g", "b", "r g b", "n", "l", "l r", "d", "", "v", "l", "t", "", "g", "", "g", "n r", "s", "s r", "w", ""] {
                    p.eval(&format!("{id}.className = '{class}'")).unwrap();
                    p.update(SIZE, &fonts, None);
                    kept += (p.view.as_ref().unwrap().1.stamp > 0) as usize;
                    p.paint(1.0, &fonts, &mut glyphs, &mut frame, None);
                    parts += frame.fresh.is_some() as usize;
                    let quick = whole(&mut p, &fonts, false);
                    assert_eq!(differing(&quick, &frame), 0, "patches, {id}: {class}");
                    assert_eq!(differing(&quick, &whole(&mut p, &fonts, true)), 0, "{lead} {id}: {class}");
                }
            }
            p.eval("c.checked = true").unwrap();
            p.update(SIZE, &fonts, None);
            let quick = whole(&mut p, &fonts, false);
            assert_eq!(differing(&quick, &whole(&mut p, &fonts, true)), 0, "checkbox");
            // The page gets a background before the commands for its new list are there.
            p.eval("a.append('x'); document.body.offsetHeight; document.body.style.background = '#fcc'; document.body.offsetHeight").unwrap();
            p.update(SIZE, &fonts, None);
            let quick = whole(&mut p, &fonts, false);
            assert_eq!(differing(&quick, &whole(&mut p, &fonts, true)), 0, "{lead} background of the page");
            assert!(kept >= least && parts >= patched, "{kept} lists kept, {parts} frames from patches");
        }
    }

    /// A scrolled picture is the last one moved, with only the rest painted. It has to look like one painted from scratch.
    #[test]
    fn scrolled_picture() {
        let fonts = Fonts::system();
        let rows: String = (0..60)
            .map(|i| format!("<p style='margin-left: {}px'>Row {i} of <a href=x>text</a> <b>bold</b><svg width=9 height=9><path d='M0 0h9L4 {}z' fill=red /></svg></p>", i % 7 * 9, i % 9))
            .collect();
        let mut p = page(&format!(
            "<style>body {{ margin: 0; background: linear-gradient(#fff, #cde); height: 1700px }} header {{ position: fixed; top: 0; left: 0; right: 0; height: 30px; background: #fffc; backdrop-filter: blur(3px) }}
            .s {{ position: sticky; top: 40px; float: right; width: 50px; height: 90px; border-radius: 9px; background: tomato; box-shadow: 0 0 8px }} .g {{ opacity: .5 }} .m {{ filter: blur(2px); height: 40px; background: #0a0 }}
            .t {{ transform: rotate(8deg); width: 80px; height: 50px; background: repeating-linear-gradient(45deg, red 0 5px, gold 0 9px) }} .f {{ background: conic-gradient(red, blue, red) fixed; height: 60px }}
            .o {{ overflow: auto; height: 70px; border: 3px dashed; border-radius: 12px }}</style>
            <div class=s></div>{rows}<header>Header</header><div class=g>{rows}</div><div class=m></div><div class=t></div><div class=f></div><div class=o>{rows}</div>{rows}"
        ));
        p.update(SIZE, &fonts, None);
        let (mut frame, mut glyphs) = (Frame::new(SIZE.0 as usize, SIZE.1 as usize), Glyphs::default());
        let mut y: f32 = 0.0;
        for i in 0..160 {
            y += [7.0, 31.0, 0.4, 63.0, -20.0, 111.0, -90.5, 500.0][i % 8];
            p.scroll_to((0.0, y));
            p.paint(1.0, &fonts, &mut glyphs, &mut frame, None);
            let fresh = whole(&mut p, &fonts, false);
            // A curve at a fractional height may come out one shade different.
            let off = frame.px.iter().zip(&fresh.px).filter(|(a, b)| a.to_le_bytes().iter().zip(b.to_le_bytes()).any(|(a, b)| a.abs_diff(b) > 1)).count();
            assert_eq!(off, 0, "step {i}, scrolled to {y}");
        }
    }

    /// Groups with filters and canvases are painted from what the last frame had ready. The picture has to be the same as a new one.
    #[test]
    fn filters_and_canvases_from_patches() {
        let (fonts, loader) = (Fonts::system(), Loader::new(|| {}));
        for filter in ["none", "blur(1px)", "blur(4px)", "blur(2px) grayscale(.5)", "drop-shadow(3px 5px 2px red)"] {
            let mut p = scripted(
                &format!("<!doctype html><style>body {{ margin: 0; height: 1500px }} .f {{ filter: {filter} }} canvas {{ position: fixed; left: 0; top: 0 }} #w {{ width: 250px; height: 200px; left: 200px; top: 100px }}
                    #d {{ position: fixed; left: 90px; top: 80px; width: 260px; height: 200px; overflow: auto; background: #fff8; backdrop-filter: blur(3px) }} #b {{ width: 60px; height: 40px; background: #0a0; margin: 30px }}</style>
                    <canvas id=c class=f width=500 height=400></canvas><canvas id=w width=100 height=80></canvas><div class=f><p>Some text in the group <b id=t>one</b><p>and more</div><div id=b class=f></div>
                    <div id=d><p>a dialog<p>with <a href=x>rows</a><p>to scroll<p>one<p>two<p>three<p>four<p>five</div><p>below<script>
                    let g = c.getContext('2d'), h = w.getContext('2d'), n = 0;
                    function step() {{ n++; g.clearRect(0, 0, 500, 400); g.fillStyle = 'red'; for (let i = 0; i < 12; i++) g.fillRect(i * 41 + n % 7, (i * 67 + n * 5) % 400, 5, 5);
                        if (n % 5 == 0) h.clearRect(0, 0, 100, 80); h.fillStyle = '#00f8'; h.fillRect(n * 9 % 90, n * 7 % 70, 9, 6); if (n % 6 == 0) h.putImageData(new ImageData(4, 4), n, 20); if (n % 11 == 0) g.clearRect(0, 0, 500, 400) }}</script>"),
                &loader,
            );
            p.run(SIZE, &fonts, &loader);
            let (mut frame, mut glyphs, mut parts) = (Frame::new(SIZE.0 as usize, SIZE.1 as usize), Glyphs::default(), 0);
            for i in 0..60 {
                if i % 4 != 3 {
                    p.eval("step()").unwrap();
                }
                match i {
                    20 | 40 => _ = p.eval("t.textContent += ' and'").unwrap(),
                    25..30 => _ = p.eval("d.scrollTop += 9").unwrap(),
                    30..36 | 50..55 => _ = p.scroll_to((0.0, (i - 29) as f32 * 11.0)),
                    45 => frame.rest(),
                    _ => {}
                }
                p.update(SIZE, &fonts, None);
                p.paint(1.0, &fonts, &mut glyphs, &mut frame, None);
                parts += frame.fresh.is_some() as usize;
                assert_eq!(differing(&frame, &whole(&mut p, &fonts, false)), 0, "{filter}, frame {i}");
            }
            assert!(parts > 25, "{filter}: {parts}");
        }
    }

    #[test]
    fn zrzut_strony_z_ruchem_bez_konca() {
        let (mut p, fonts, loader) = (page("<style>@keyframes a { to { opacity: 0 } } div { animation: a 1s infinite }</style><div>a</div>"), Fonts::system(), Loader::new(|| {}));
        let start = Instant::now();
        p.run(SIZE, &fonts, &loader);
        assert!(start.elapsed() < Duration::from_secs(5) && p.height() > 0.0);
        assert!(p.moves_in().is_some());
    }

    /// Usunięte węzły oddają pamięć w tej samej chwili, w której powstają zdarzenia o przerwaniu ich ruchu.
    #[test]
    fn zdarzenia_usunietych_elementow() {
        let (fonts, loader) = (Fonts::system(), Loader::new(|| {}));
        let mut p = scripted(
            "<style>@keyframes a { to { opacity: 0 } } b { animation: a 9s infinite }</style><div id=d></div><script>
                let kept, seen = 0;
                addEventListener('animationcancel', () => seen++, true);
                setTimeout(() => { d.innerHTML = '<b></b>'.repeat(4000); kept = d.firstChild; kept.onanimationcancel = () => seen += 10 }, 1);
                addEventListener('animationstart', () => setTimeout(() => { d.textContent = '' }, 1), {capture: true, once: true})</script>",
            &loader,
        );
        p.run(SIZE, &fonts, &loader);
        for _ in 0..30 {
            std::thread::sleep(Duration::from_millis(20));
            p.work(SIZE, &fonts);
            p.frame();
            p.update(SIZE, &fonts, Some(&loader));
        }
        assert_eq!(p.eval("d.childNodes.length + ' ' + seen").as_deref(), Ok("0 10"));
    }

    /// Style zapamiętane z poprzedniego układu dają to samo co policzone od nowa, a pełny układ nie zapomina reszty strony.
    #[test]
    fn pamiec_stylow_po_zmianach() {
        let (fonts, loader) = (Fonts::system(), Loader::new(|| {}));
        let mut p = scripted(
            "<!doctype html><style>*, ::before, ::after { box-sizing: border-box } .w { container-type: inline-size } @container (width > 300px) { i { height: 9px } }
                p:lang(pl) { margin: 7px } p:dir(rtl) { padding: 3px } .a p { border: 2px solid } .b + p { width: 50px } #e:empty + p { padding-left: 4px } u:nth-child(1 of .c) { display: block; width: 33px } h1::before { content: attr(id) } p { transition: color 1s } #i:empty, #o:empty { min-width: 8px } #q:has(+ .b) { max-width: 70px } #o:has(> :not(.b)) { max-width: 60px }</style>
                <h1 id=h>x</h1><section id=s><p id=p>x</p></section><div id=b></div><p id=q>y</p><div id=e></div><p id=f>z</p><div><u id=u>1</u><u id=v>2</u></div><div class=w id=w style='width: 200px'><i id=i style='display: block'></i></div><div id=o></div><script></script>",
            &loader,
        );
        p.run(SIZE, &fonts, &loader);
        // Po każdej zmianie rośnie też nagłówek, więc układ częściowy nie wystarczy.
        let steps = [
            ("s.lang = 'pl'", "getComputedStyle(p).marginTop", "7px"),
            ("s.dir = 'rtl'", "getComputedStyle(p).paddingTop", "3px"),
            ("s.className = 'a'", "getComputedStyle(p).borderTopWidth", "2px"),
            ("b.className = 'b'", "q.offsetWidth", "50"),
            ("w.style.width = '400px'", "i.offsetHeight", "9"),
            ("window.y = document.createElement('div'); y.innerHTML = '<i style=\"display: block\"></i>'; s.append(y)", "y.firstChild.offsetHeight", "0"),
            // Other rules reach into an element that has moved.
            ("w.append(y)", "y.firstChild.offsetHeight", "9"),
            ("e.append('x')", "getComputedStyle(f).paddingLeft", "0px"),
            ("e.textContent = ''", "getComputedStyle(f).paddingLeft", "4px"),
            ("v.className = 'c'", "v.offsetWidth", "33"),
            ("s.className = ''", "getComputedStyle(p).borderTopWidth", "0px"),
            ("w.style.width = '100px'", "i.offsetHeight", "0"),
            ("i.append(document.createElement('style'))", "getComputedStyle(i).minWidth", "0px"),
            ("i.textContent = ''", "getComputedStyle(i).minWidth", "8px"),
            ("e.className = 'b'", "getComputedStyle(q).maxWidth", "70px"),
            ("window.x = document.createElement('u'); q.after(x)", "getComputedStyle(q).maxWidth", "none"),
            ("x.remove()", "getComputedStyle(q).maxWidth", "70px"),
            ("o.append(x)", "getComputedStyle(o).maxWidth", "60px"),
            ("x.remove()", "getComputedStyle(o).maxWidth", "none"),
            ("o.append(' ')", "getComputedStyle(o).minWidth", "0px"),
        ];
        for (change, ask, want) in steps {
            let got = p.eval(&format!("{change}; h.textContent += ' długi nagłówek strony, który się zawija'; document.body.offsetHeight + '|' + ({ask})"));
            let got = got.unwrap();
            let (high, value) = got.split_once('|').unwrap();
            assert_eq!(value, want, "{change}");
            assert!(p.known.len() > 8, "{change}: {}", p.known.len());
            p.known.clear();
            p.dirty = true;
            assert_eq!(p.eval("document.body.offsetHeight + ''").as_deref(), Ok(high), "{change}");
        }
    }

    /// The first picture waits for the sheets of the page, also when the parser has stopped at a script that is still on its way.
    #[test]
    fn nothing_to_show_without_sheets() {
        let (fonts, loader) = (Fonts::system(), Loader::new(|| {}));
        let html = "<!doctype html><link rel=stylesheet href='http://127.0.0.1:9/a.css'><body><p>text<script src='http://127.0.0.1:9/a.js'></script>";
        let mut p = scripted(html, &loader);
        for _ in 0..5 {
            p.work(SIZE, &fonts);
            assert!(!p.ready());
        }
        p.stop();
        assert!(p.ready());
    }

    /// `load` comes at once also when a script has asked about the layout before the first picture, not when something else wakes the page.
    #[test]
    fn load_does_not_wait_for_a_wake_up() {
        let (fonts, loader) = (Fonts::system(), Loader::new(|| {}));
        // The line break after the script counts: the parser adds it once the layout already exists.
        let mut p = scripted("<!doctype html><style>p { color: red }</style><p>text</p><script>document.body.offsetTop</script>\n</html>", &loader);
        while p.scripts_loading() {
            assert!(p.work(SIZE, &fonts).is_some() || !p.scripts_loading(), "nothing would wake the page");
        }
    }

    /// `getComputedStyle` gives the used distances of positioned boxes, which scripts read with `parseFloat`. As in Chrome.
    #[test]
    fn distances_of_positioned_boxes_are_lengths() {
        let loader = Loader::new(|| {});
        let html = "<!doctype html><style>body { margin: 8px } #c { position: relative; border: 3px solid; width: 300px; height: 200px; padding: 10px } #a { position: absolute; margin: 5px; width: 50px; height: 20px } #p { position: absolute; top: 10%; left: 25%; width: 10px; height: 10px } #r { position: relative; bottom: 4px; left: 10% }</style><div id=c><div style='height: 40px'></div><div id=a></div><div id=p></div><div id=r></div><i id=t style='top: auto'></i></div><script></script>";
        let mut p = scripted(html, &loader);
        let fonts = Fonts::system();
        while p.scripts_loading() {
            p.work(SIZE, &fonts);
        }
        for (id, want) in [("a", "50px 250px 140px 10px"), ("p", "22px 230px 188px 80px"), ("r", "-4px -30px 4px 30px"), ("t", "auto auto auto auto")] {
            let got = p.eval(&format!("['top', 'right', 'bottom', 'left'].map((s) => getComputedStyle({id})[s]).join(' ')"));
            assert_eq!(got.as_deref(), Ok(want), "{id}");
        }
    }

    /// It is as tall as the text, and not as the line, which Bootstrap makes as tall as the field.
    #[test]
    fn the_caret_is_as_tall_as_the_text() {
        let loader = Loader::new(|| {});
        let html = "<!doctype html><style>body { margin: 0 } * { font: 20px/100px sans-serif; border: 0; padding: 0 } input { display: block }</style><input id=a><input id=b value=x><input placeholder=y id=c><style>#c::-webkit-input-placeholder { color: rgb(1, 2, 3) }</style><script></script>";
        let mut p = scripted(html, &loader);
        let fonts = Fonts::system();
        while p.scripts_loading() {
            p.work(SIZE, &fonts);
        }
        for (id, middle) in [("a", 50.0), ("b", 150.0)] {
            p.eval(&format!("{id}.focus()")).unwrap();
            p.update(SIZE, &fonts, None);
            let r = p.caret(&fonts).unwrap().1;
            assert!((20.0..32.0).contains(&r.h()) && ((r.y0 + r.y1) / 2.0 - middle).abs() < 4.0, "{id}: {r:?}");
        }
        assert_eq!(p.eval("getComputedStyle(c, '::placeholder').color").as_deref(), Ok("rgb(1, 2, 3)"));
    }

    /// Frameworks put a sticky header in an inline element of their own, `<app-header><div>`. That is no containing block,
    /// so the header stays as long as the block around it, and the width of an inline element is no length.
    #[test]
    fn a_header_in_an_inline_element_sticks() {
        let loader = Loader::new(|| {});
        let mut p = scripted("<!doctype html><style>body { margin: 0 } #h { position: sticky; top: 0; height: 50px } #b { height: 3000px }</style><x-root><div><x-head id=x><div id=h>h</div></x-head><div id=b></div></div></x-root><script></script>", &loader);
        let fonts = Fonts::system();
        while p.scripts_loading() {
            p.work(SIZE, &fonts);
        }
        assert_eq!(p.eval("scrollTo(0, 900); [scrollY, h.getBoundingClientRect().top, getComputedStyle(x).width].join()").as_deref(), Ok("900,0,auto"));
    }

    /// The place of the element that takes focus comes from the new layout, also when a script has asked about the old one.
    #[test]
    fn focus_in_a_page_that_has_shrunk() {
        let loader = Loader::new(|| {});
        let mut p = scripted("<!doctype html><body><script></script>", &loader);
        let fonts = Fonts::system();
        while p.scripts_loading() {
            p.work(SIZE, &fonts);
        }
        let code = "document.body.innerHTML = '<div><p>x</p></div>'.repeat(500) + '<input id=i>'; const far = i.getBoundingClientRect().y > 1000;
            for (const d of document.querySelectorAll('div')) d.remove(); i.autofocus = true; const near = i.getBoundingClientRect().y < 100; [far, near, document.activeElement === i].join()";
        assert_eq!(p.eval(code).as_deref(), Ok("true,true,true"));
    }

    /// A place in a text is a number of bytes, and the text under a selection may change.
    #[test]
    fn a_selection_in_a_text_that_changes() {
        let (fonts, loader) = (Fonts::system(), Loader::new(|| {}));
        let mut p = scripted("<!doctype html><body><p id=t>abc</p><script></script>", &loader);
        p.run(SIZE, &fonts, &loader);
        p.select_page();
        assert_eq!(p.selected_text(), "abc");
        p.eval("t.firstChild.data = 'zażółć'; document.body.offsetHeight").unwrap();
        assert_eq!(p.selected_text(), "za");
        p.key(&Key::Right, Mods { shift: true, ..Mods::default() });
        assert_eq!(p.selected_text(), "zaż");
    }

    /// The numbers are those of Chromium, or follow from the page. What isn't drawn has an empty box in the corner, as the specification says.
    #[test]
    fn parts_of_a_drawing_have_places() {
        const PAGE: &str = "<!doctype html><style>body { margin: 0 } svg { display: block } .in { cursor: help } #under:hover { fill: red }</style>
            <div style='transform: translate(10px, 4px); width: 300px'><svg id=s width=300 height=200 viewBox='0 0 150 100' style='border: 1px solid'>
            <g id=g transform='translate(5 30)'><rect id=turned width=10 height=10 transform='rotate(45)'/><circle id=c cx=30 cy=5 r=5 stroke=red stroke-width=4 /></g>
            <rect id=empty x=3 y=4 width=0 height=7 /><ellipse id=round cx=9 cy=9 rx=-5 ry=2 /><g id=none display=none><rect id=lost width=5 height=6 /></g><defs><g id=kept><rect x=1 y=1 width=6 height=6 /></g></defs><use id=u href='#kept' x=60 y=60 />
            <svg id=inner x=10 y=5 width=20 height=20 viewBox='0 0 10 10'><rect id=deep x=1 y=1 width=8 height=8 /></svg><text id=t x=100 y=50>ab  <tspan id=part>\u{1F980}d</tspan> </text></svg></div>
            <div id=under style='height: 50px'></div>
            <svg id=over width=300 height=50 style='margin-top: -50px; pointer-events: none'><path id=way d='M0 0h30v30h-30zM10 10v10h10v-10z' pointer-events=auto class=in /><path id=line d='M50 10h50' fill=none stroke=black stroke-width=6 pointer-events=auto />
            <g clip-path='inset(0 0 0 20px)' pointer-events=all><rect id=cut x=200 width=40 height=20 fill=none /></g></svg><script>
            const $ = id => document.getElementById(id), list = (...v) => v.map(v => +v.toFixed(2)).join(' ');
            const box = id => { const b = $(id).getBBox(); return list(b.x, b.y, b.width, b.height) }, rect = id => { const b = $(id).getBoundingClientRect(); return list(b.x, b.y, b.width, b.height) };
            const way = m => list(m.a, m.b, m.c, m.d, m.e, m.f), at = (x, y) => document.elementFromPoint(x, y)?.id;</script>";
        let (fonts, loader) = (Fonts::system(), Loader::new(|| {}));
        let mut p = scripted(PAGE, &loader);
        p.run(SIZE, &fonts, &loader);
        let mut ask = |q: &str| p.eval(q).unwrap_or_else(|e| format!("{q}: {e}"));
        for (question, answer) in [
            ("box('turned')", "0 0 10 10"),
            ("box('g')", "-7.07 0 42.07 14.14"),
            ("box('c')", "25 0 10 10"),
            ("rect('c')", "71 65 20 20"),
            ("box('empty') + '; ' + rect('empty')", "0 0 0 0; 17 13 0 14"),
            ("box('round')", "7 7 4 4"),
            ("box('none') + '; ' + box('lost') + '; ' + rect('none')", "0 0 0 0; 0 0 5 6; 0 0 0 0"),
            ("box('kept') + '; ' + $('kept').getClientRects().length", "1 1 6 6; 0"),
            ("box('u')", "61 61 6 6"),
            ("box('deep') + '; ' + way($('deep').getCTM()) + '; ' + way($('deep').getScreenCTM())", "1 1 8 8; 2 0 0 2 10 5; 4 0 0 4 31 15"),
            ("way($('inner').getCTM())", "4 0 0 4 20 10"),
            ("way($('g').getScreenCTM())", "2 0 0 2 21 65"),
            // The space before the part belongs to the text, and the one at the end to nobody.
            ("[$('t').getNumberOfChars(), $('part').getNumberOfChars(), $('part').getSubStringLength(1, 1)].join()", "6,3,0"),
            ("$('t').getSubStringLength(0, 3) + $('part').getComputedTextLength() == $('t').getComputedTextLength()", "true"),
            ("$('part').getStartPositionOfChar(0).x == 100 + $('t').getSubStringLength(0, 3) && $('t').getEndPositionOfChar(5).x == 100 + $('t').getComputedTextLength()", "true"),
            ("try { $('part').getExtentOfChar(3) } catch (e) { e.name }", "IndexSizeError"),
            ("const e = $('t').getExtentOfChar(1); $('t').getCharNumAtPosition({ x: e.x + 1, y: e.y + 1 })", "1"),
            ("$('t').firstChild.data = 'abc'; $('t').getNumberOfChars()", "6"),
            // Where nothing answers, what lies under the drawing does.
            ("[at(5, 215), at(15, 218), at(70, 213), at(70, 230), at(210, 210), at(230, 210), at(15, 100)].join()", "way,under,line,under,under,cut,s"),
            ("[$('way').isPointInFill({ x: 15, y: 15 }), $('way').isPointInStroke({ x: 0, y: 5 }), $('line').isPointInStroke(new DOMPoint(60, 12))].join()", "false,false,true"),
            ("document.elementsFromPoint(85, 75).map(e => e.id || e.localName).join()", "c,s,div,body,html"),
        ] {
            assert_eq!(ask(question), answer, "{question}");
        }
        p.moved(Some((5.0, 215.0)));
        assert_eq!((p.cursor(), p.eval("document.querySelector('path:hover')?.id").unwrap()), (rf_css::style::Cursor::Help, "way".into()));
        p.moved(Some((15.0, 218.0)));
        assert_eq!((p.cursor(), p.eval("document.querySelector('#under:hover') != null").unwrap()), (rf_css::style::Cursor::Default, "true".into()));
    }

    /// A drawing that is put off while a script asks for places still tells what moves in it.
    #[test]
    fn motion_in_a_drawing_that_was_put_off() {
        const PAGE: &str = "<!doctype html><style>@keyframes cut { to { clip-path: circle(20%) } } .cut { animation: cut 20s -5s }</style><body><script></script>";
        let (fonts, loader) = (Fonts::system(), Loader::new(|| {}));
        let mut p = scripted(PAGE, &loader);
        p.run(SIZE, &fonts, &loader);
        let code = "document.body.innerHTML = '<svg id=s width=100 height=100><circle id=c class=cut r=40 /></svg>'; const high = s.getBoundingClientRect().height;
            const [a] = document.getAnimations(); [high, a?.effect.target.id, a?.effect.getComputedTiming().progress >= .25, c.getAnimations()[0] === a].join()";
        assert_eq!(p.eval(code).as_deref(), Ok("100,c,true,true"));
    }

    /// Whatever scripts and the reader do to a page between two layouts, nothing may look for a box or a letter of the old one.
    /// `FROM` and `SEEDS` choose the seeds.
    #[test]
    fn nothing_outlives_its_layout() {
        const PAGE: &str = r"<!doctype html><style>body { margin: 0 } .s { overflow: auto; height: 60px; width: 200px } .k { position: sticky; top: 0 } .f { position: fixed; top: 5px } .h { display: none } .c { columns: 2 } .t { transform: translate(3px, 4px) }
            ::selection { color: red } ::highlight(x) { background: lime } .g { display: grid; scroll-snap-type: y mandatory } .w { container-type: inline-size } @container (width > 150px) { p { letter-spacing: 1px } } .n { transition: height .05s, opacity .05s } .z { height: 90px; opacity: .4 }</style><body><script>
            let seed = SEED, kept = [];
            const next = n => (seed = (seed * 1103515245 + 12345) % 2147483648) >> 8 ? seed % 9973 % n : 0, any = l => l[next(l.length)];
            const all = () => [...document.querySelectorAll('body, body *')].filter(n => n.localName != 'script');
            const words = () => any(['alpha beta ', 'żółw \u{1F980} x', '\u05d0\u05d1 abc', 'a', '', ' long words that take a line or two of the page ', 'e\u0301\n q']);
            const make = () => { const e = document.createElement(any(['p', 'div', 'div', 'span', 'b', 'a', 'input', 'textarea', 'select', 'button', 'iframe', 'details', 'table', 'canvas', 'img', 'svg', 'input', 'label']));
                e.className = any(['', 's', 'k', 'f', 'h', 'c', 't', 'g', 'w', 'n', 's c']); if (e.localName == 'a') e.href = '#' + next(9);
                if (e.localName == 'input') { e.type = any(['text', 'password', 'range', 'checkbox', 'number', 'text']); e.value = words() } else if (e.localName == 'iframe') e.srcdoc = any(['<p>in', '<input autofocus>abc', '<script>parent.kept.push(document.body)<\/script><p>q']);
                else if (e.localName == 'img') { e.loading = any(['lazy', 'eager']); e.src = 'data:image/gif;base64,R0lGODlhAQABAAAAACH5BAEKAAEALAAAAAABAAEAAAICTAEAOw=='; }
                else if (e.localName == 'select') e.innerHTML = '<option>a<option>b'; else if (e.localName == 'svg') e.innerHTML = '<g transform=scale(2)><rect width=30 height=9 /><text y=20>' + words() + '</text></g><use href=#3 />'; else if (!next(3)) e.innerHTML = '<p>one <b>two</b></p><div><i>three</i></div>'.repeat(1 + next(12)); else e.textContent = words();
                if (!next(6)) e.contentEditable = true; if (!next(6)) e.tabIndex = 0; if (!next(9)) e.autofocus = true; if (!next(6)) e.id = next(9); return e };
            const at = n => [n, next((n.data ?? n.childNodes).length + 1)];
            const deep = () => { let n = any(all()); while (n.firstChild && next(4)) n = any([...n.childNodes]); return n };
            const ask = n => [() => n.getBoundingClientRect().y, () => n.offsetTop, () => n.offsetParent, () => n.getClientRects().length, () => getComputedStyle(n).width, () => getComputedStyle(n).color, () => n.scrollHeight, () => n.innerText, () => document.elementFromPoint(next(300), next(200)), () => any([...document.querySelectorAll('svg *')])?.getBBox(), () => any([...document.querySelectorAll('text')])?.getComputedTextLength(),
                () => { const r = new Range(); r.setStart(...at(deep())); return r.getBoundingClientRect().x }, () => document.caretRangeFromPoint?.(next(300), next(200)), () => getSelection().toString(), () => n.checkVisibility()][next(15)]();
            const change = () => { const n = any(all()), m = any(all()), top = n == document.body;
                [() => n.append(make()), () => n.append(make()), () => n.prepend(make()), () => !top && n.before(make()), () => !top && n.remove(), () => !top && n.replaceWith(make()), () => { if (!next(20)) document.body.innerHTML = words() }, () => { kept.push(n) }, () => { kept = [] },
                 () => n.className = any(['', 's', 'k', 'f', 'h', 'c', 't', 'n', 'n z', 'z']), () => { const t = deep(); if (t.data !== undefined) t.data = words() }, () => { const t = deep(); if (t.data !== undefined) t.splitText(next(t.length + 1)) }, () => n.normalize(),
                 () => !n.contains(m) && !m.contains(n) && m.append(n), () => n.focus(), () => n.focus(), () => n.blur(), () => n.scrollIntoView({ block: any(['start', 'end', 'nearest', 'center']) }), () => scrollTo(0, next(2000)), () => n.scrollTop = next(300), () => n.scrollBy?.({ top: next(300), behavior: 'smooth' }),
                 () => { const s = getSelection(), a = at(deep()), b = at(deep()); s.setBaseAndExtent(...a, ...b) }, () => getSelection().removeAllRanges(), () => { const r = new Range(); r.setStart(...at(deep())); r.setEnd(...at(deep())); CSS.highlights.set('x', new Highlight(r)) }, () => { if ('value' in n) n.value = words() }, () => { n.setSelectionRange?.(next(9), next(20)) },
                 () => n.animate({ opacity: [0, 1] }, 30), () => n.toggleAttribute('open'), () => n.toggleAttribute('disabled'), () => n.contentEditable = any(['true', 'false']), () => document.execCommand(any(['insertText', 'delete', 'bold', 'selectAll', 'undo']), false, 'zz'), () => location.hash = next(9),
                 () => { if (!n.shadowRoot && n.localName == 'div') n.attachShadow({ mode: 'open' }).innerHTML = '<slot></slot><p>shade</p>' }, () => n.shadowRoot && (n.shadowRoot.innerHTML = '<p>other</p>'), () => { new IntersectionObserver(() => ask(n)).observe(n); new ResizeObserver(() => { try { change() } catch {} }).observe(n) }][next(35)]() };
            const turn = k => { while (all().length < 9) document.body.append(make()); for (let i = 0; i < k; i++) try { next(2) ? change() : ask(any(all())) } catch {} };
            for (const e of ['focusin', 'blur', 'scroll', 'input', 'selectionchange', 'pointerdown', 'keydown']) document.addEventListener(e, () => next(4) || turn(2), true);
            turn(50);
            </script>";
        let number = |name: &str, or: u32| std::env::var(name).map_or(or, |v| v.parse().unwrap());
        let (fonts, loader, from) = (Fonts::system(), Loader::new(|| {}), number("FROM", 1));
        let mut bad = vec![];
        for seed in from..from + number("SEEDS", 60) {
            let run = std::panic::AssertUnwindSafe(|| {
                let mut state = seed.wrapping_mul(7919);
                let mut next = |n: u32| {
                    state = state.wrapping_mul(1103515245).wrapping_add(12345) % (1 << 31);
                    (state >> 8) % n
                };
                let mut p = scripted(&PAGE.replace("SEED", &seed.to_string()), &loader);
                p.run(SIZE, &fonts, &loader);
                assert_eq!(p.eval("typeof turn").as_deref(), Ok("function"));
                for _ in 0..60 {
                    let at = (next(SIZE.0 as u32) as f32, next(SIZE.1 as u32) as f32);
                    let mods = Mods { shift: next(4) == 0, ctrl: next(9) == 0, alt: false };
                    match next(22) {
                        0..=5 => _ = p.eval(&format!("turn({})", 1 + next(8))),
                        6 => _ = p.press(at, 1 + next(3) as u8, mods),
                        7 => _ = p.release(at, mods, false),
                        8 | 9 => _ = p.moved(Some(at)),
                        10 => _ = p.wheel(at, 0.0, next(200) as f32 - 100.0),
                        11..=13 => {
                            let keys = [Key::Text("ą".into()), Key::Text("a".into()), Key::Enter, Key::Tab, Key::Backspace, Key::Delete, Key::Left, Key::Right, Key::Up, Key::Down, Key::Home, Key::End, Key::PageDown, Key::Escape];
                            _ = p.key(&keys[next(14) as usize], mods);
                        }
                        14 => _ = p.find(["a", "one", "", "\u{5d0}"][next(4) as usize]),
                        15 => _ = p.find_step(next(3) as isize - 1),
                        16 => _ = (p.selected_text(), p.cursor(), p.on_bar(at), p.hovered_link()),
                        17 => p.tick(0.016),
                        18 => {
                            if next(6) == 0 {
                                p.sleep();
                            }
                        }
                        19 => _ = (p.paste(&rf_script::Load::plain("in\nto")), next(3) == 0 && { p.cut(); true }),
                        _ => {
                            p.work(SIZE, &fonts);
                            p.update(SIZE, &fonts, Some(&loader));
                            p.frame();
                            whole(&mut p, &fonts, false);
                        }
                    }
                }
            });
            if std::panic::catch_unwind(run).is_err() {
                eprintln!("seed {seed}");
                bad.push(seed);
            }
        }
        assert!(bad.is_empty(), "{} seeds: {bad:?}", bad.len());
    }

    /// Making the paint commands must not ask for another layout, or the page never rests.
    #[test]
    fn a_follower_of_a_sticky_box_rests() {
        let (mut p, fonts) = (page("<!doctype html><style>:root { padding: 40px; block-size: 200% } body { height: 100% } #s { position: sticky; top: 0; anchor-name: --s } #a { position: absolute; position-anchor: --s; position-area: bottom span-right } #b { position: absolute; position-anchor: --s; top: anchor(outside); right: anchor(inside) }</style><div id=s>s</div><div id=a>a</div><div id=b>b</div>"), Fonts::system());
        p.update(SIZE, &fonts, None);
        p.scroll_to((0.0, 100.0));
        for _ in 0..3 {
            p.update(SIZE, &fonts, None);
        }
        assert!(!p.outdated());
    }

    /// The first picture of a long page comes from its start, and nobody but the reader notices.
    #[test]
    fn the_start_of_a_long_page_comes_first() {
        let (fonts, loader) = (Fonts::system(), Loader::new(|| {}));
        let html = format!("<!doctype html><style>p:last-child {{ color: red }}</style><body>{}<script></script>", "<p>one <b>two</b></p>".repeat(9000));
        let mut p = scripted(&html, &loader);
        while p.scripts_loading() {
            p.work(SIZE, &fonts);
        }
        // `load` has asked for a layout, which in the window comes after the first picture.
        (p.view, p.dirty) = (None, true);
        p.update(SIZE, &fonts, Some(&loader));
        assert!(p.is_early() && p.outdated());
        let part = p.height();
        let start = whole(&mut p, &fonts, false);
        // A script asks about the whole page.
        let asked: f32 = p.eval("document.body.offsetHeight + ''").unwrap().parse().unwrap();
        assert!(asked > 3.0 * part && !p.is_early(), "{asked} {part}");
        p.update(SIZE, &fonts, Some(&loader));
        assert!(!p.outdated());
        assert_eq!(differing(&start, &whole(&mut p, &fonts, false)), 0);
        p.dirty = true;
        assert_eq!(p.eval("document.body.offsetHeight + ''").unwrap().parse::<f32>().unwrap(), asked);
    }

    /// Rules with every reach that a change can have.
    const CSS: &str = "* { margin: 0 } .a .b { color: #010000 } .a > .c { width: 11px } .b + .c { height: 12px } .c ~ .a .d { color: #020000 } p:first-child { padding-left: 1px } p:nth-child(2n) .d { padding-top: 2px }
            p:last-child > * { border-top: 3px solid } .d:not(.a .d) { padding-right: 4px } :not(.b) > .a { margin-left: 5px } .a:not(:empty) .c { margin-top: 6px } [data-x] .b, .c[data-x='1'] { padding-bottom: 7px }
            .d:has(.a) { width: 60px } p:has(+ .b) .c { height: 8px } :is(.a, .b) :is(.c, .d) { letter-spacing: 1px } .b::before { content: attr(data-x); width: 9px } .a .d::before { content: 'x'; width: 10px } .e .a { --v: 13px } .d { min-width: var(--v, 0px) }
            #i .a .b { max-width: 77px } .c:empty { min-height: 14px } u + p, .e > u { height: 15px } @layer m { .d { opacity: .5 } } .c > .e { opacity: inherit; width: inherit } .a.b { display: flex; font-size: 20px } .b .d { max-width: 3em } .d:dir(rtl) + .c { word-spacing: 2px }
            *, ::before, ::after { --s: 1px; --t: 2px; --u: } .e { --s: 6px } .a > :not([data-x]) ~ :not([data-x]) { margin-right: var(--s) } .c + * > :not(.d) + p { margin-bottom: 9px } .b > :nth-child(3) { padding-top: var(--t) }
            .d ~ :not(.a) > * { margin-right: 5px } :not(.c):nth-last-child(2) .e { margin-bottom: 4px }";

    /// What a script sees of every element.
    const LOOK: &str = r"const look = () => [...document.querySelectorAll('body, body *')].filter(n => n.localName != 'script').map((n, i) => { const s = getComputedStyle(n), b = getComputedStyle(n, '::before'), r = n.getBoundingClientRect();
        return [i, n.localName, n.className, s.color, s.width, s.height, s.padding, s.margin, s.borderTopWidth, s.letterSpacing, s.minWidth, s.maxWidth, s.minHeight, s.textIndent, s.opacity, s.wordSpacing, s.direction, b.content, b.width, ...[r.x, r.y, r.width, r.height].map(v => Math.round(v * 50) / 50)].join(' ') }).join('\n');";

    /// After any series of changes, the remembered styles must equal those computed from scratch.
    #[test]
    fn remembered_styles_under_random_changes() {
        let (fonts, loader) = (Fonts::system(), Loader::new(|| {}));
        let from: usize = std::env::var("FROM").map_or(7, |v| v.parse().unwrap());
        for seed in from..from + 3 {
        let mut p = scripted(
            &format!(
                "<!doctype html><style>{CSS}</style><body><div id=i></div><script>
                let seed = SEED, all = () => [...document.querySelectorAll('body, body *')].filter(n => n.localName != 'script');
                const next = n => (seed = (seed * 1103515245 + 12345) % 2147483648) >> 8 ? seed % 9973 % n : 0, any = l => l[next(l.length)];
                const rule = () => {{
                    const s = any([...document.styleSheets]), c = any('abcde'), i = next(s.cssRules.length + 1);
                    if (next(3) == 0 && s.cssRules.length > 3) s.deleteRule(next(s.cssRules.length));
                    else s.insertRule(any(['.' + c + ' {{ --s: ' + next(9) + 'px }}', '.' + c + ' > * {{ margin-left: ' + next(9) + 'px }}', '.' + c + ':has(.a) {{ text-indent: 3px }}', '@media (width > 10px) {{ .' + c + ' {{ letter-spacing: 2px }} }}',
                        '@layer m {{ .' + c + ' {{ opacity: .6 }} }}', '.' + c + '::before {{ content: \"y\"; width: 7px }}', ':not(.' + c + ') ~ * {{ text-indent: 8px }}', '.' + c + ' {{ border-top: 1px solid }}']), next(2) ? s.cssRules.length : i);
                }};
                function change() {{
                    const list = all(), n = any(list), m = any(list), c = any('abcde');
                    const make = () => {{ const e = document.createElement(any(['p', 'p', 'u', 'div'])); e.className = any('abcde') + ' ' + any('abcde'); return e }};
                    [() => n.classList.toggle(c), () => n.classList.toggle(c), () => n.append(make()), () => n.prepend(make()), () => n.append(make()), () => n.localName != 'body' && n.after(make()),
                     () => !n.contains(m) && !m.contains(n) && m.append(n), () => list.length > 40 && n.id != 'i' && n.localName != 'body' && n.remove(), () => n.toggleAttribute('data-x'), () => n.setAttribute('data-x', next(2)),
                     () => n.style.color = any(['', 'red']), () => n.append('t'), () => n.lastChild && n.lastChild.nodeType == 3 && n.lastChild.remove(), () => {{
                        const s = document.createElement('style'); s.textContent = '.' + any('abcde') + ' .' + c + ' {{ text-indent: ' + next(30) + 'px }} ' + any(['', '@layer m {{ .' + c + ' {{ opacity: .7 }} }}', '@layer n {{ .' + c + ' {{ opacity: .8 }} }}']);
                        document.querySelectorAll('style').length < 9 && any([document.head, document.body]).append(s) }},
                     () => n.style.transform = any(['', 'translateX(4px)']), () => n.style.position = any(['', 'absolute', 'fixed', 'relative']), () => n.style.left = any(['', '9px']), () => n.dir = any(['', 'auto', 'rtl']),
                     () => n.append('\u{5d0}'), rule, rule, rule, () => {{ const s = any([...document.querySelectorAll('style')].slice(1)); s && any([() => s.remove(), () => s.media = any(['', 'print', 'all']), () => s.textContent = '.' + c + ' + * {{ margin-top: 1px }}'])() }}][next(23)]();
                }}
                {LOOK}
                </script>"
            ).replace("SEED", &seed.to_string()),
            &loader,
        );
        p.run(SIZE, &fonts, &loader);
        let mut kept = 0;
        for round in 0..300 {
            let got = p.eval("for (let i = next(4); i >= 0; i--) change(); document.body.offsetHeight; look()").unwrap();
            kept += p.known.len();
            (p.dirty, p.cascade, p.view) = (true, None, None);
            let want = p.eval("document.body.offsetHeight; look()").unwrap();
            let bad = got.lines().zip(want.lines()).find(|(a, b)| a != b);
            assert!(got == want, "seed {seed}, round {round}: {bad:?}");
        }
        assert!(kept > 300 * 20, "{kept}");
        }
    }

    /// A page laid out many times while it was arriving must equal one laid out at once.
    #[test]
    fn a_page_that_grows_in_pieces() {
        let (fonts, loader) = (Fonts::system(), Loader::new(|| {}));
        for seed in 1..60 {
            let mut state = seed * 7919_u32;
            let mut next = |n: usize| {
                state = state.wrapping_mul(1103515245).wrapping_add(12345) % (1 << 31);
                (state >> 8) as usize % n
            };
            let (mut body, mut open) = (String::new(), vec![]);
            for _ in 0..90 {
                match next(9) {
                    0..=2 => {
                        let (tag, dir) = (["div", "p", "u", "div", "table"][next(5)], ["", "", "", " dir=auto", " data-x=1"][next(5)]);
                        let class = |i: usize| ["a", "b", "c", "d", "e"][i];
                        body += &format!("<{tag}{dir} class='{} {}'>", class(next(5)), class(next(5)));
                        open.push(tag);
                    }
                    3 | 4 => open.pop().into_iter().for_each(|t| body += &format!("</{t}>")),
                    5 => body += ["text ", " ", "\u{5d0}", "<!-- -->"][next(4)],
                    6 => body += &format!("<style>.{} .b {{ text-indent: {}px }}</style>", ["a", "c", "d"][next(3)], next(30)),
                    _ => body += "<script>document.body.offsetHeight</script>",
                }
            }
            let mut p = scripted(&format!("<!doctype html><style>{CSS}</style><script>{LOOK}</script><body>{body}"), &loader);
            p.run(SIZE, &fonts, &loader);
            let got = p.eval("document.body.offsetHeight; look()").unwrap();
            (p.dirty, p.cascade, p.view) = (true, None, None);
            let want = p.eval("document.body.offsetHeight; look()").unwrap();
            let bad = got.lines().zip(want.lines()).find(|(a, b)| a != b);
            assert!(got.lines().count() > 5 && got == want, "seed {seed}: {bad:?}\n{body}");
        }
    }

    /// Scrolling moves such an animation in the same frame, without a new layout or list, and then the page rests.
    #[test]
    fn an_animation_on_scrolling() {
        let (mut p, fonts) = (page("<!doctype html><style>body { margin: 0; height: 1400px; display: flow-root } @keyframes g { from { transform: scaleX(0) } } @keyframes f { from { opacity: 0 } }
            #a { position: fixed; top: 0; width: 100%; height: 9px; background: red; transform-origin: 0 0; animation: g linear; animation-timeline: scroll() }
            #b { margin-top: 600px; width: 90px; height: 100px; background: #06c; animation: f linear both; animation-timeline: view(); animation-range: entry 0% cover 40% }</style><div id=a></div><div id=b></div>"), Fonts::system());
        p.update(SIZE, &fonts, None);
        let (mut frame, mut glyphs) = (Frame::new(SIZE.0 as usize, SIZE.1 as usize), Glyphs::default());
        let red = |f: &Frame| f.px[..SIZE.0 as usize].iter().filter(|p| **p & 0xFF_FFFF == 0xFF_0000).count();
        for (y, wide) in [(0.0, 0), (500.0, 250), (300.0, 150), (1000.0, 500), (0.0, 0)] {
            assert!(p.scroll_to((0.0, y)) == p.outdated() && !p.behind(), "{y}");
            p.frame();
            assert!(!p.behind(), "{y}: only the commands change");
            p.update(SIZE, &fonts, None);
            p.paint(1.0, &fonts, &mut glyphs, &mut frame, None);
            assert_eq!(red(&frame), wide, "{y}");
            assert!(p.moves_in().is_none() && !p.outdated() && !p.wants_frame(), "{y}: the page rests");
            assert_eq!(differing(&frame, &whole(&mut p, &fonts, true)), 0, "{y}");
        }
    }

    /// Elements that look alike share a style until they move, and each still has to move alone.
    #[test]
    fn look_alikes_move_one_at_a_time() {
        let (mut p, fonts) = (page("<!doctype html><style>body { margin: 0; padding-top: 50px } @keyframes o { from, to { background: #00f } } i { display: block; width: 50px; height: 100px; margin-bottom: 100px; background: #f00; animation: o linear;
            animation-timeline: view(); animation-range: contain }</style><i></i><i></i><i></i>"), Fonts::system());
        p.update(SIZE, &fonts, None);
        // Rows of the picture and their colours. Only what is seen whole is blue.
        for (y, want) in [(0.0, [(60, 0xFF), (260, 0xFF)]), (100.0, [(10, 0xFF_0000), (160, 0xFF)]), (100.0, [(160, 0xFF), (360, 0xFF_0000)]), (200.0, [(60, 0xFF), (260, 0xFF)])] {
            p.scroll_to((0.0, y));
            p.frame();
            p.update(SIZE, &fonts, None);
            let f = whole(&mut p, &fonts, false);
            assert_eq!(want.map(|(row, _)| (row, f.px[row * SIZE.0 as usize] & 0xFF_FFFF)), want, "{y}");
        }
    }

    /// Names, ranges, insets and keyframes that name a part of the timeline.
    #[test]
    fn view_timelines_and_their_ranges() {
        let loader = Loader::new(|| {});
        let html = "<!doctype html><style>#s { overflow: auto; width: 200px; height: 200px } .gap { height: 300px } #t { height: 100px; view-timeline: --t; z-index: -1 } @keyframes z { from { z-index: 0 } to { z-index: 100 } }
            @keyframes n { entry 0% { z-index: 0 } entry 100% { z-index: 50 } exit 0% { z-index: 50 } exit 100% { z-index: 100 } }</style><div style='timeline-scope: --t'><i id=o></i><div id=s><div class=gap></div><div id=t></div><div class=gap></div></div></div><script></script>";
        let mut p = scripted(html, &loader);
        let fonts = Fonts::system();
        while p.scripts_loading() {
            p.work(SIZE, &fonts);
        }
        // The element comes in from 100 to 200 px, and goes out from 300 to 400.
        for (style, places) in [
            ("animation: z linear; animation-timeline: view()", [(100, "0"), (250, "50"), (400, "100"), (50, "auto")]),
            ("animation: z linear both; animation-timeline: --t; animation-range: entry", [(100, "0"), (150, "50"), (200, "100"), (50, "0")]),
            ("animation: z linear; animation-timeline: view(25px); animation-range: contain", [(225, "0"), (250, "50"), (275, "auto"), (200, "auto")]),
            ("animation: z linear; animation-timeline: --t; animation-range: exit 50% cover 100%", [(350, "0"), (375, "50"), (400, "100"), (340, "auto")]),
            ("animation: n linear; animation-timeline: --t", [(150, "25"), (200, "50"), (300, "50"), (350, "75")]),
            ("animation: z 1s linear 1s; animation-timeline: --t", [(250, "0"), (325, "50"), (400, "100"), (200, "auto")]),
        ] {
            let el = if style.contains("view(") { "t" } else { "o" };
            p.eval(&format!("for (const e of [o, t]) e.style = ''; {el}.style = '{style}'; {el}.style.zIndex = 'auto'")).unwrap();
            for (y, want) in places {
                p.eval(&format!("s.scrollTop = {y}")).unwrap();
                p.update(SIZE, &fonts, Some(&loader));
                p.frame();
                p.update(SIZE, &fonts, Some(&loader));
                assert_eq!(p.eval(&format!("getComputedStyle({el}).zIndex")).as_deref(), Ok(want), "{style} at {y}");
            }
        }
    }

    #[test]
    fn motion_out_of_the_window_rests() {
        let (fonts, loader) = (Fonts::system(), Loader::new(|| {}));
        let frames = "@keyframes turn { to { transform: rotate(360deg) } } @keyframes come { 50% { transform: translateY(-2900px) } } @keyframes shine { to { opacity: 0 } }
            @keyframes grow { to { height: 99px } } @keyframes slide { to { left: 9px } }";
        let open = |css: &str, inside: &str| {
            let html = format!("<!doctype html><style>{frames} #a {{ width: 50px; height: 50px; margin-top: 3000px; margin-bottom: 3000px }} {css}</style><body><div id=a>{inside}</div><script></script>");
            let mut p = scripted(&html, &loader);
            p.run(SIZE, &fonts, &loader);
            for _ in 0..3 {
                p.update(SIZE, &fonts, Some(&loader));
                std::thread::sleep(Duration::from_millis(20));
                p.frame();
            }
            p.update(SIZE, &fonts, Some(&loader));
            p
        };
        let runs = |p: &Page| p.moves_in() == Some(Duration::ZERO);
        for css in ["turn 100s", "shine 100s", "turn 100s infinite, shine 90s infinite"] {
            let mut p = open(&format!("#a {{ animation: {css} linear }}"), "x");
            assert!(!runs(&p) && p.moves_in().is_some_and(|t| t > Duration::from_secs(80)), "{css}: {:?}", p.moves_in());
            // It moves as soon as it can be seen, and for a script it has never stood still.
            p.scroll_to((0.0, 2900.0));
            assert!(runs(&p), "{css}");
            p.scroll_to((0.0, 0.0));
            assert!(!runs(&p), "{css}");
            let look = "getComputedStyle(a).opacity + getComputedStyle(a).transform";
            let before = p.eval(look).unwrap();
            std::thread::sleep(Duration::from_millis(60));
            assert_ne!(p.eval(look).unwrap(), before, "{css}");
        }
        // These get into the window, change the layout or are moved by something else.
        for (css, inside) in [
            ("#a { animation: come 100s }", ""),
            ("#a { animation: grow 100s }", ""),
            ("#a { animation: turn 100s, slide 100s }", ""),
            ("#a { animation: turn 100s; position: fixed; top: 0; margin: 0 }", ""),
            ("#a { animation: turn 100s } #b { position: fixed; top: 0 }", "<p id=b>x"),
            ("#a { animation: turn 100s; box-shadow: 0 -3000px red }", ""),
            ("#a { animation: turn 100s } #b { margin-top: -2990px }", "<p id=b>x"),
            ("#a { animation: come 100s } #b { animation: turn 100s }", "<p id=b>x"),
            ("#a { opacity: .5; transition: opacity 100s } #a.on { opacity: 1 }", "<script>document.body.offsetTop; a.className = 'on'</script>"),
        ] {
            assert!(runs(&open(css, inside)), "{css}");
        }
        // Its events come in time.
        let mut p = open("#a { animation: turn .1s 3 }", "<script>said = ''; for (const t of ['start', 'iteration', 'end']) a.addEventListener('animation' + t, () => said += t[0])</script>");
        let start = Instant::now();
        while p.moves_in().is_some() && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(p.moves_in().unwrap());
            p.frame();
        }
        assert_eq!(p.eval("said").as_deref(), Ok("siie"));
    }

    #[test]
    fn strona_bez_ruchu_nie_budzi() {
        let (mut p, fonts) = (page("<style>div { animation: a 1s; transition: all 1s }</style><div>a</div>"), Fonts::system());
        p.update(SIZE, &fonts, None);
        assert!(p.moves_in().is_none() && !p.wants_frame());
        // Opóźniona animacja budzi dopiero na swój początek.
        let mut p = page("<style>@keyframes a { to { opacity: 0 } } div { animation: a 1s 5s }</style><div>a</div>");
        p.update(SIZE, &fonts, None);
        p.frame();
        assert!(p.moves_in().is_some_and(|d| d > Duration::from_secs(4)) && !p.wants_frame());
    }
}
