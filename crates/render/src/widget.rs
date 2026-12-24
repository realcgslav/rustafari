//! Wygląd natywnych kontrolek formularza. Położenia i kolory zmierzone w Chrome.

use crate::{
    list::{Builder, Draw},
    path::Path,
    scroll::Motion,
    shape::{Rect, Shape},
};
use rf_css::{Color, Style, style::{BorderStyle, ListStyle}};
use rf_layout::{ACCENT, Widget, symbol_size};

/// Kolor wyłączonego zaznaczenia.
const OFF: Color = Color::rgb(0xD1, 0xD1, 0xD1);
const TRACK: Color = Color::rgb(0xEF, 0xEF, 0xEF);

fn round(rect: Rect, r: f32) -> Shape {
    Shape { rect, radii: [(r, r); 4] }.normalize()
}

impl Builder<'_> {
    /// Punktor listy, którego lewa krawędź leży w `x`, a tekst obok ma linię bazową `base`.
    pub(crate) fn symbol(&mut self, k: ListStyle, (x, base): (f32, f32), ascent: f32, clip: u32, s: &Style) {
        let size = symbol_size(k, s.font_size, ascent);
        if matches!(k, ListStyle::Open | ListStyle::Closed) {
            let at = |(u, v): (f32, f32)| (x + u * size, base - size + v * size);
            let corners = match (k, s.rtl) {
                (ListStyle::Open, _) => [(0.0, 0.07), (1.0, 0.07), (0.5, 0.93)],
                (_, false) => [(0.07, 0.0), (0.93, 0.5), (0.07, 1.0)],
                (_, true) => [(0.93, 0.0), (0.07, 0.5), (0.93, 1.0)],
            };
            let mut path = Path::default();
            path.move_to(at(corners[0]));
            corners[1..].iter().for_each(|&c| path.line_to(at(c)));
            path.close();
            return self.push(clip, Draw::Path { path, color: s.color, width: 0.0 });
        }
        let top = base - ascent + (1.5 * (ascent - (ascent * 2.0 / 3.0).floor())).floor();
        let rect = Rect::new(x, top, size, size);
        match k {
            ListStyle::Disc => self.push(clip, Draw::Fill(round(rect, size / 2.0), s.color)),
            ListStyle::Circle => {
                let outer = round(rect, size / 2.0);
                self.push(clip, Draw::Border { outer, widths: [1.0; 4], colors: [s.color; 4], styles: [BorderStyle::Solid; 4] });
            }
            _ => self.push(clip, Draw::Fill(rect.into(), s.color)),
        }
    }

    pub(crate) fn paint_widget(&mut self, widget: Widget, shape: Shape, clip: u32, s: &Style) {
        let r = shape.rect;
        if let Widget::Symbol(k) = widget {
            return self.symbol(k, (r.x0, r.y1), r.h(), clip, s);
        }
        if !s.native {
            return;
        }
        let (cx, cy) = ((r.x0 + r.x1) / 2.0, (r.y0 + r.y1) / 2.0);
        let accent = |off: bool| if off { OFF } else { s.accent.unwrap_or(ACCENT) };
        match widget {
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
                    (true, _) => Color::rgb(0xED, 0xED, 0xED),
                    (_, true) => Color::BLACK,
                    _ => Color::rgb(255, 255, 255),
                };
                self.corner(clip, (cx, cy - size * 0.08), (size * 0.42, size * 0.75), (size * 0.16).max(1.0), mark);
            }
            Widget::Select => self.corner(clip, (r.x1 - 9.0, cy - 2.0), (7.0, 7.0), 2.0, s.color),
            Widget::Color(color) => {
                let swatch = r.grow([-6.0, -5.0, -6.0, -5.0]);
                self.push(clip, Draw::Fill(swatch.into(), color));
                self.outline(clip, swatch.into(), Color::rgb(0x77, 0x77, 0x77));
            }
            Widget::Bar { at, color } => {
                let track = Rect::new(r.x0, cy - 4.0, r.w(), 8.0);
                let color = if color == ACCENT { accent(false) } else { color };
                let end = track.x0 + track.w() * at.unwrap_or(0.0);
                self.track(clip, round(track, 4.0), Rect { x1: end, ..track }, color, false);
                if at.is_none() {
                    // Bez animacji pokazujemy kawałek, tak jak pierwsza klatka w Chrome.
                    let w = track.w() * 0.2;
                    self.push(clip, Draw::Fill(round(Rect::new(track.x0 + 3.0, track.y0, w, track.h()), 4.0), color));
                }
            }
            Widget::Range { at, off } => {
                let size = 16.0f32.min(r.h());
                let x = r.x0 + (r.w() - size) * at;
                let track = Rect::new(r.x0 + 1.0, cy - 4.0, r.w() - 2.0, 8.0);
                self.track(clip, round(track, 4.0), Rect { x1: x + size / 2.0, ..track }, accent(off), off);
                self.push(clip, Draw::Fill(round(Rect::new(x, cy - size / 2.0, size, size), size / 2.0), accent(off)));
            }
            _ => {}
        }
    }

    /// Zaokrąglony tor wypełniony kolorem do prostokąta `done`.
    fn track(&mut self, clip: u32, shape: Shape, done: Rect, color: Color, off: bool) {
        let (inside, rim) = if off { (Color::rgb(0xF8, 0xF8, 0xF8), OFF) } else { (TRACK, Color::rgb(0xB2, 0xB2, 0xB2)) };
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

    /// Dwie krawędzie prostokąta obróconego o 45 stopni: dają i „ptaszka”, i strzałkę w dół.
    fn corner(&mut self, clip: u32, (x, y): (f32, f32), (w, h): (f32, f32), t: f32, color: Color) {
        let (sin, cos) = std::f32::consts::FRAC_PI_4.sin_cos();
        let end = self.list.items.len() + 2;
        self.push(clip, Draw::Layer { end, matrix: [cos, sin, -sin, cos, x, y].into(), fixed: false, fx: Box::default() });
        let outer = Rect::new(-w / 2.0, -h / 2.0, w, h).into();
        self.push(0, Draw::Border { outer, widths: [0.0, t, t, 0.0], colors: [color; 4], styles: [BorderStyle::Solid; 4] });
    }
}
