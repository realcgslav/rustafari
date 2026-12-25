//! The controls of a film: where they are and what they look like. One plan serves both the drawing and the mouse.

use rf_render::Rect;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Part {
    Play,
    Seek,
    Mute,
    Volume,
    Full,
    /// The strip between the buttons. A click there means nothing, so it must not stop the film.
    Strip,
}

/// What the controls show.
pub struct Look<'a> {
    /// The size of the element's content.
    pub size: (f32, f32),
    pub video: bool,
    pub sound: bool,
    pub playing: bool,
    pub full: bool,
    pub now: f64,
    pub length: Option<f64>,
    pub loaded: &'a [(f64, f64)],
    /// Zero when muted.
    pub volume: f64,
    pub hover: Option<Part>,
    /// Said in place of the controls when the film can't be played.
    pub trouble: Option<&'a str>,
}

const TALL: f32 = 40.0;
const BUTTON: f32 = 32.0;

pub struct Plan {
    strip: Rect,
    parts: Vec<(Part, Rect)>,
    time: Option<(f32, String)>,
}

/// Seconds as people write them.
fn clock(t: f64) -> String {
    let t = t.max(0.0) as u64;
    if t >= 3600 { format!("{}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60) } else { format!("{}:{:02}", t / 60, t % 60) }
}

impl Look<'_> {
    pub fn plan(&self) -> Plan {
        let (w, h) = self.size;
        let tall = TALL.min(h);
        let top = if self.video { h - tall } else { (h - tall) / 2.0 };
        let strip = Rect::new(0.0, top, w, tall);
        let mut plan = Plan { strip, parts: vec![], time: None };
        if self.trouble.is_some() || w < BUTTON {
            return plan;
        }
        let button = |x: f32| Rect::new(x, top, BUTTON, tall);
        let (mut left, mut right) = (4.0, w - 4.0);
        plan.parts.push((Part::Play, button(left)));
        left += BUTTON;
        if self.video && w >= 96.0 {
            right -= BUTTON;
            plan.parts.push((Part::Full, button(right)));
        }
        if self.sound && w >= 160.0 {
            if w >= 360.0 {
                right -= 64.0;
                plan.parts.push((Part::Volume, Rect::new(right, top, 56.0, tall)));
            }
            right -= BUTTON;
            plan.parts.push((Part::Mute, button(right)));
        }
        if w >= 240.0 {
            let end = self.length.map(|l| format!(" / {}", clock(l))).unwrap_or_default();
            let text = clock(self.now) + &end;
            // As wide as the longest time of this film, so the line next to it stands still.
            let widest = self.length.map_or(text.len(), |l| clock(l).len() * 2 + 3);
            plan.time = Some((left + 4.0, text));
            left += widest as f32 * 6.4 + 12.0;
        }
        if self.length.is_some() && right - left >= 40.0 {
            plan.parts.push((Part::Seek, Rect::new(left + 4.0, top, right - left - 12.0, tall)));
        }
        plan
    }

    /// Where the line of time ends: it moves by half a pixel, ten times a second at most. Every other moment gives the same
    /// drawing, so nothing is painted for it.
    fn step(&self, long: f32) -> f64 {
        let step = (self.length.unwrap_or(0.0) / (2.0 * long as f64)).max(0.1);
        if self.playing { (self.now / step).floor() * step } else { self.now }
    }

    /// The controls as a drawing.
    pub fn draw(&self) -> String {
        let (w, h) = self.size;
        let ink = if self.video { "#fff" } else { "#2b2b2b" };
        let mut out = format!("<svg xmlns='http://www.w3.org/2000/svg' width='{w}' height='{h}' viewBox='0 0 {w} {h}' fill='{ink}' font-family='sans-serif' font-size='12'>");
        let plan = self.plan();
        let s = &plan.strip;
        if let Some(t) = self.trouble {
            let back = if self.video { "#1c1c1c" } else { "#f1f1f1" };
            let r = if self.video { 0.0 } else { s.h() / 2.0 };
            let (y, tall) = if self.video { (0.0, h) } else { (s.y0, s.h()) };
            let words = t.replace('&', "&amp;").replace('<', "&lt;");
            out += &format!("<rect y='{y}' width='{w}' height='{tall}' rx='{r}' fill='{back}'/><text x='{}' y='{}' text-anchor='middle' opacity='.75'>{words}</text></svg>", w / 2.0, y + tall / 2.0 + 4.0);
            return out;
        }
        if self.video {
            // Only as much shade as white signs need on a bright film.
            let tall = 72f32.min(h);
            out += &format!("<linearGradient id='s' x1='0' y1='0' x2='0' y2='1'><stop offset='0' stop-opacity='0'/><stop offset='.5' stop-opacity='.22'/><stop offset='1' stop-opacity='.6'/></linearGradient><rect y='{}' width='{w}' height='{tall}' fill='url(#s)'/>", h - tall);
        } else {
            out += &format!("<rect y='{}' width='{w}' height='{}' rx='{}' fill='#f1f1f1'/>", s.y0, s.h(), s.h() / 2.0);
        }
        let middle = (s.y0 + s.y1) / 2.0;
        if let Some((x, t)) = &plan.time {
            out += &format!("<text x='{x}' y='{}' opacity='.9'>{t}</text>", middle + 4.0);
        }
        for (part, r) in &plan.parts {
            let hover = self.hover == Some(*part);
            let icon = match part {
                Part::Play if self.playing => "<path d='M7 5h3.4v14H7zM13.6 5H17v14h-3.4z'/>",
                Part::Play => "<path d='M8 5.2v13.6a.6.6 0 0 0 .9.5l10.8-6.8a.6.6 0 0 0 0-1L8.9 4.7a.6.6 0 0 0-.9.5z'/>",
                Part::Full if self.full => "<path fill='none' stroke='INK' stroke-width='1.8' d='M9.5 4.5v5h-5M14.5 4.5v5h5M9.5 19.5v-5h-5M14.5 19.5v-5h5'/>",
                Part::Full => "<path fill='none' stroke='INK' stroke-width='1.8' d='M4.9 9.5V4.9h4.6M14.5 4.9h4.6v4.6M4.9 14.5v4.6h4.6M14.5 19.1h4.6v-4.6'/>",
                Part::Mute if self.volume == 0.0 => "<path d='M4 9.5v5h3.2L12 18.6V5.4L7.2 9.5z'/><path fill='none' stroke='INK' stroke-width='1.8' stroke-linecap='round' d='M15.5 9.5l5 5M20.5 9.5l-5 5'/>",
                Part::Mute if self.volume < 0.5 => "<path d='M4 9.5v5h3.2L12 18.6V5.4L7.2 9.5z'/><path fill='none' stroke='INK' stroke-width='1.8' stroke-linecap='round' d='M15 9.3a4 4 0 0 1 0 5.4'/>",
                Part::Mute => "<path d='M4 9.5v5h3.2L12 18.6V5.4L7.2 9.5z'/><path fill='none' stroke='INK' stroke-width='1.8' stroke-linecap='round' d='M15 9.3a4 4 0 0 1 0 5.4M17.3 6.6a7.6 7.6 0 0 1 0 10.8'/>",
                Part::Seek | Part::Volume => {
                    let long = r.w();
                    let length = self.length.unwrap_or(0.0).max(1e-6);
                    let now = self.step(long);
                    let k = if *part == Part::Seek { (now / length).clamp(0.0, 1.0) as f32 } else { self.volume as f32 };
                    let thick = if hover { 4.0 } else { 3.0 };
                    let line = |from: f32, to: f32, opacity: f32| format!("<rect x='{}' y='{}' width='{}' height='{thick}' rx='{}' opacity='{opacity}'/>", r.x0 + from * long, middle - thick / 2.0, ((to - from) * long).max(0.0), thick / 2.0);
                    out += &line(0.0, 1.0, 0.25);
                    if *part == Part::Seek {
                        for (a, b) in self.loaded.iter().filter(|l| l.1 > now) {
                            out += &line((a.max(now) / length).min(1.0) as f32, (b / length).min(1.0) as f32, 0.3);
                        }
                    }
                    out += &line(0.0, k, 1.0);
                    if hover {
                        out += &format!("<circle cx='{}' cy='{middle}' r='6'/>", r.x0 + k * long);
                    }
                    continue;
                }
                Part::Strip => continue,
            };
            out += &format!("<g opacity='{}' transform='translate({} {}) scale(.8333)'>{}</g>", if hover { 1.0 } else { 0.88 }, (r.x0 + r.x1) / 2.0 - 10.0, middle - 10.0, icon.replace("INK", ink));
        }
        out + "</svg>"
    }
}

impl Plan {
    pub fn at(&self, p: (f32, f32)) -> Option<Part> {
        let inside = |r: &Rect| (r.x0..r.x1).contains(&p.0) && (r.y0..r.y1).contains(&p.1);
        // A line is thin, so its ends may be missed by a little.
        let near = |part: Part, r: &Rect| inside(&if matches!(part, Part::Seek | Part::Volume) { r.grow([0.0, 6.0, 0.0, 6.0]) } else { *r });
        self.parts.iter().find(|(part, r)| near(*part, r)).map(|p| p.0).or_else(|| inside(&self.strip).then_some(Part::Strip))
    }

    /// Which part of a line lies at `x`, from zero to one.
    pub fn share(&self, part: Part, x: f32) -> Option<f64> {
        let r = self.parts.iter().find(|p| p.0 == part)?.1;
        Some(((x - r.x0) / r.w().max(1.0)).clamp(0.0, 1.0) as f64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(w: f32, h: f32) -> Look<'static> {
        Look { size: (w, h), video: true, sound: true, playing: false, full: false, now: 65.0, length: Some(3725.0), loaded: &[], volume: 1.0, hover: None, trouble: None }
    }

    #[test]
    fn parts_never_overlap_and_stay_inside() {
        for w in [20.0, 60.0, 100.0, 170.0, 250.0, 365.0, 640.0, 1920.0] {
            let plan = look(w, 200.0).plan();
            for (i, (a, r)) in plan.parts.iter().enumerate() {
                assert!(r.x0 >= 0.0 && r.x1 <= w && r.y1 <= 200.0, "{a:?} at width {w}");
                assert!(plan.parts[..i].iter().all(|(_, o)| o.and(r).is_empty()), "{a:?} at width {w}");
            }
        }
    }

    #[test]
    fn time_and_places() {
        assert_eq!((clock(0.0), clock(65.9), clock(3725.0)), ("0:00".into(), "1:05".into(), "1:02:05".into()));
        let plan = look(640.0, 360.0).plan();
        assert_eq!(plan.at((20.0, 340.0)), Some(Part::Play));
        assert_eq!(plan.at((620.0, 340.0)), Some(Part::Full));
        assert_eq!(plan.at((300.0, 100.0)), None);
        assert_eq!(plan.share(Part::Seek, 0.0), Some(0.0));
        assert_eq!(plan.share(Part::Seek, 1000.0), Some(1.0));
    }
}
