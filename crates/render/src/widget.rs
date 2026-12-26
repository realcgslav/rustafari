//! Wygląd natywnych kontrolek formularza. Położenia i kolory zmierzone w Chrome.

use crate::{
    list::{Builder, Draw},
    path::Path,
    scroll::Motion,
    shape::{Rect, Shape},
};
use rf_css::{Color, Style, style::{BorderStyle, ListStyle, WritingMode}};
use rf_layout::{ACCENT, Id, Turn, Widget, symbol_size};

/// What is switched on in a disabled control, the inside of a bar, the same in a disabled one, and the line around it. Light and dark.
const OFF: [Color; 2] = [Color::rgb(0xD1, 0xD1, 0xD1), Color::rgb(0x75, 0x75, 0x75)];
const TRACK: [Color; 2] = [Color::rgb(0xEF, 0xEF, 0xEF), Color::rgb(0x3B, 0x3B, 0x3B)];
const TRACK_OFF: [Color; 2] = [Color::rgb(0xF8, 0xF8, 0xF8), Color::rgb(0x36, 0x36, 0x36)];
const RIM: [Color; 2] = [Color::rgb(0xB2, 0xB2, 0xB2), Color::rgb(0x85, 0x85, 0x85)];
const RIM_OFF: [Color; 2] = [OFF[0], Color::rgb(0x62, 0x62, 0x62)];

fn round(rect: Rect, r: f32) -> Shape {
    Shape { rect, radii: [(r, r); 4] }.normalize()
}

impl Builder<'_> {
    /// Punktor listy, który zaczyna się w `x`, a tekst obok ma linię bazową `base`. Położenie liczy się przed obrotem wierszy.
    pub(crate) fn symbol(&mut self, k: ListStyle, (x, base): (f32, f32), turn: Turn, ascent: f32, clip: u32, s: &Style) {
        let ink = s.rare.text_fill.map_or(s.color, |c| c.resolve(s.color));
        let size = symbol_size(k, s.font_size, ascent);
        if matches!(k, ListStyle::Open | ListStyle::Closed) {
            let at = |(u, v): (f32, f32)| turn.point((x + u * size, base - size + v * size));
            let corners = match (k, s.rtl) {
                (ListStyle::Open, _) => [(0.0, 0.07), (1.0, 0.07), (0.5, 0.93)],
                (_, false) => [(0.07, 0.0), (0.93, 0.5), (0.07, 1.0)],
                (_, true) => [(0.93, 0.0), (0.07, 0.5), (0.93, 1.0)],
            };
            let mut path = Path::default();
            path.move_to(at(corners[0]));
            corners[1..].iter().for_each(|&c| path.line_to(at(c)));
            path.close();
            return self.push(clip, Draw::Path { path, color: ink, width: 0.0 });
        }
        let top = base - ascent + (1.5 * (ascent - (ascent * 2.0 / 3.0).floor())).floor();
        let rect = Rect::from(turn.rect((x, top, size, size)));
        match k {
            ListStyle::Disc => self.push(clip, Draw::Fill(round(rect, size / 2.0), ink)),
            ListStyle::Circle => {
                let outer = round(rect, size / 2.0);
                self.push(clip, Draw::Border { outer, widths: [1.0; 4], colors: [ink; 4], styles: [BorderStyle::Solid; 4] });
            }
            _ => self.push(clip, Draw::Fill(rect.into(), ink)),
        }
    }

    pub(crate) fn paint_widget(&mut self, id: Id, widget: Widget, shape: Shape, clip: u32, s: &Style) {
        let r = shape.rect;
        let (cx, cy) = ((r.x0 + r.x1) / 2.0, (r.y0 + r.y1) / 2.0);
        let k = s.rare.zoomed;
        let mode = usize::from(s.dark);
        let accent = |off: bool| if off { OFF[mode] } else { rf_layout::accent(s) };
        // Paski i suwaki rosną wzdłuż wiersza. Liczymy je w poziomie, od lewej, a `place` przenosi wynik na właściwe miejsce.
        let vertical = s.writing_mode.vertical();
        let back = s.rtl != (s.writing_mode == WritingMode::SidewaysLr);
        let line = if vertical { Rect::new(r.x0, r.y0, r.h(), r.w()) } else { r };
        let place = |b: Rect| {
            let b = if back { Rect { x0: line.x0 + line.x1 - b.x1, x1: line.x0 + line.x1 - b.x0, ..b } } else { b };
            if vertical { Rect { x0: r.x0 + b.y0 - r.y0, y0: r.y0 + b.x0 - r.x0, x1: r.x0 + b.y1 - r.y0, y1: r.y0 + b.x1 - r.x0 } } else { b }
        };
        let middle = (line.y0 + line.y1) / 2.0;
        match widget {
            Widget::Color(color) => {
                let gap = if vertical { [-5.0, -6.0, -5.0, -6.0] } else { [-6.0, -5.0, -6.0, -5.0] };
                let swatch = r.grow(gap.map(|g: f32| g * k));
                self.push(clip, Draw::Fill(swatch.into(), color));
                self.outline(clip, swatch.into(), Color::rgb(0x77, 0x77, 0x77));
            }
            Widget::Range { at, off } => {
                let size = (16.0 * k).min(line.h());
                let x = line.x0 + (line.w() - size) * at;
                if s.native {
                    let track = Rect::new(line.x0 + k, middle - 4.0 * k, line.w() - 2.0 * k, 8.0 * k);
                    self.track(clip, round(place(track), 4.0 * k), place(Rect { x1: x + size / 2.0, ..track }), accent(off), (off, mode));
                }
                if self.tree.slider_thumb(id).is_none() {
                    self.push(clip, Draw::Fill(round(place(Rect::new(x, middle - size / 2.0, size, size)), size / 2.0), accent(off)));
                }
            }
            // Tak wygląda w Chrome pasek, któremu strona zabrała natywny wygląd.
            Widget::Bar { at, color: ACCENT } if !s.native => {
                self.push(clip, Draw::Fill(r.into(), Color::rgb(0x80, 0x80, 0x80)));
                self.push(clip, Draw::Fill(place(Rect { x1: line.x0 + line.w() * at.unwrap_or(0.0), ..line }).into(), Color::rgb(0, 0x80, 0)));
            }
            _ if !s.native => {}
            Widget::Check { round: true, on: true, off } => {
                self.push(clip, Draw::Border { outer: shape, widths: [1.0; 4], colors: [accent(off); 4], styles: [BorderStyle::Solid; 4] });
                let gap = r.w().min(r.h()) * 0.23;
                self.push(clip, Draw::Fill(shape.grow([-gap; 4]), accent(off)));
            }
            Widget::Check { round: false, on: true, off } => {
                let (color, size) = (accent(off), r.w().min(r.h()));
                self.push(clip, Draw::Fill(shape, color));
                let light = 299 * color.r as u32 + 587 * color.g as u32 + 114 * color.b as u32 > 170_000;
                let mark = match (off, light) {
                    // On the dark one the mark is a hole.
                    _ if s.dark && (off || light) => TRACK[1],
                    (true, _) => Color::rgb(0xED, 0xED, 0xED),
                    (_, true) => Color::BLACK,
                    _ => Color::rgb(255, 255, 255),
                };
                self.corner(clip, (cx, cy - size * 0.08), (size * 0.42, size * 0.75), { let t = (size * 0.16).max(1.0); [0.0, t, t, 0.0] }, mark);
            }
            Widget::Select => {
                // Strzałka stoi na końcu wiersza i pokazuje, gdzie otworzy się lista.
                let (left, t) = (s.writing_mode == WritingMode::VerticalRl || s.writing_mode == WritingMode::SidewaysRl, 2.0 * k);
                let edges = if !vertical { [0.0, t, t, 0.0] } else if left { [0.0, 0.0, t, t] } else { [t, t, 0.0, 0.0] };
                let tip = place(Rect::new(line.x1 - 9.0 * k, middle, 0.0, 0.0));
                let at = if !vertical { (tip.x0, cy - t) } else { (cx + if left { t } else { -t }, tip.y0) };
                self.corner(clip, at, (7.0 * k, 7.0 * k), edges, s.color);
            }
            Widget::Bar { at, color } => {
                let track = Rect::new(line.x0, middle - 4.0 * k, line.w(), 8.0 * k);
                let color = match color {
                    ACCENT => accent(false),
                    c if !s.dark => c,
                    // Good, middling and bad.
                    Color { r: 0x10, .. } => Color::rgb(0x74, 0xB3, 0x74),
                    Color { r: 0xFF, .. } => Color::rgb(0xF2, 0xC8, 0x12),
                    _ => Color::rgb(0xE9, 0x8F, 0x6D),
                };
                let end = track.x0 + track.w() * at.unwrap_or(0.0);
                self.track(clip, round(place(track), 4.0 * k), place(Rect { x1: end, ..track }), color, (false, mode));
                if at.is_none() {
                    // Bez animacji pokazujemy kawałek, tak jak pierwsza klatka w Chrome.
                    let w = track.w() * 0.2;
                    self.push(clip, Draw::Fill(round(place(Rect::new(track.x0 + 3.0 * k, track.y0, w, track.h())), 4.0 * k), color));
                }
            }
            _ => {}
        }
    }

    /// Zaokrąglony tor wypełniony kolorem do prostokąta `done`.
    fn track(&mut self, clip: u32, shape: Shape, done: Rect, color: Color, (off, mode): (bool, usize)) {
        let (inside, rim) = if off { (TRACK_OFF[mode], RIM_OFF[mode]) } else { (TRACK[mode], RIM[mode]) };
        self.push(clip, Draw::Fill(shape, inside));
        self.outline(clip, shape, rim);
        if done.w() > 0.0 {
            let clip = self.list.clip(done.into(), clip, Motion::None);
            self.push(clip, Draw::Fill(shape, color));
            self.outline(clip, shape, Color { a: 77, ..Color::rgb(0x76, 0x76, 0x76) });
        }
    }

    fn outline(&mut self, clip: u32, outer: Shape, color: Color) {
        self.push(clip, Draw::Border { outer, widths: [1.0; 4], colors: [color; 4], styles: [BorderStyle::Solid; 4] });
    }

    /// Dwie krawędzie prostokąta obróconego o 45 stopni: dają i „ptaszka”, i strzałkę.
    fn corner(&mut self, clip: u32, (x, y): (f32, f32), (w, h): (f32, f32), widths: [f32; 4], color: Color) {
        let (sin, cos) = std::f32::consts::FRAC_PI_4.sin_cos();
        let end = self.list.items.len() + 2;
        self.push(clip, Draw::Layer { end, matrix: [cos, sin, -sin, cos, x, y].into(), origin: (0.0, 0.0), fixed: false, owner: None, fx: Box::default() });
        let outer = Rect::new(-w / 2.0, -h / 2.0, w, h).into();
        self.push(0, Draw::Border { outer, widths, colors: [color; 4], styles: [BorderStyle::Solid; 4] });
    }
}
