//! Motion paths: `offset-path` and how the element sits on it.

use crate::{
    computed::{self, len, number},
    mix::{Mix, Mixer},
    style::{Figure, RefBox},
    values::Len,
};
use std::rc::Rc;

/// Where a ray ends.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Reach {
    ClosestSide,
    ClosestCorner,
    FarthestSide,
    FarthestCorner,
    Sides,
}

impl Reach {
    pub(crate) const TABLE: &[(&str, Reach)] = &[
        ("closest-side", Reach::ClosestSide),
        ("closest-corner", Reach::ClosestCorner),
        ("farthest-side", Reach::FarthestSide),
        ("farthest-corner", Reach::FarthestCorner),
        ("sides", Reach::Sides),
    ];
}

#[derive(Clone, PartialEq, Debug)]
pub enum OffsetPath {
    /// Degrees clockwise from the top. Without a position the ray starts where `offset-position` says.
    Ray { angle: f32, reach: Reach, contain: bool, at: Option<(Len, Len)>, area: RefBox },
    /// The outline of a figure in a box of the container, or of the box itself.
    /// `placed` is false for a circle or an ellipse that leaves its centre to `offset-position`.
    Figure { figure: Option<Figure>, placed: bool, area: RefBox },
}

impl OffsetPath {
    pub(crate) fn css(&self) -> String {
        let outer = |text: String, area: RefBox| if area == RefBox::Border { text } else { format!("{text} {}", area_name(area)) };
        match self {
            OffsetPath::Ray { angle, reach, contain, at, area } => {
                let mut out = format!("ray({}deg", number(*angle));
                if *reach != Reach::ClosestSide {
                    out = format!("{out} {}", Reach::TABLE.iter().find(|r| r.1 == *reach).unwrap().0);
                }
                if *contain {
                    out += " contain";
                }
                if let Some((x, y)) = at {
                    out = format!("{out} at {} {}", len(x), len(y));
                }
                outer(out + ")", *area)
            }
            OffsetPath::Figure { figure: None, area, .. } => area_name(*area).into(),
            OffsetPath::Figure { figure: Some(f), placed, area } => {
                let text = computed::figure(f);
                outer(if *placed { text } else { text.split(" at ").next().unwrap_or_default().trim_end_matches(')').to_owned() + ")" }, *area)
            }
        }
    }
}

fn area_name(b: RefBox) -> &'static str {
    RefBox::TABLE.iter().find(|t| t.1 == b).map_or("border-box", |t| t.0)
}

impl Mix for Rc<OffsetPath> {
    fn mix(&self, to: &Self, t: f32, k: &Mixer) -> Option<Self> {
        Some(Rc::new(match (&**self, &**to) {
            (OffsetPath::Ray { angle: a, reach, contain, at, area }, OffsetPath::Ray { angle: b, reach: r, contain: c, at: p, area: o }) if (reach, contain, area) == (r, c, o) => {
                OffsetPath::Ray { angle: a + (b - a) * t, reach: *reach, contain: *contain, at: at.mix(p, t, k)?, area: *area }
            }
            (OffsetPath::Figure { figure: a, placed, area }, OffsetPath::Figure { figure: b, placed: p, area: o }) if (placed, area) == (p, o) => {
                OffsetPath::Figure { figure: a.mix(b, t, k)?, placed: *placed, area: *area }
            }
            _ => return None,
        }))
    }
    fn grown(&self, k: f32) -> Self {
        Rc::new(match &**self {
            OffsetPath::Ray { angle, reach, contain, at, area } => OffsetPath::Ray { angle: *angle, reach: *reach, contain: *contain, at: at.grown(k), area: *area },
            OffsetPath::Figure { figure, placed, area } => OffsetPath::Figure { figure: figure.grown(k), placed: *placed, area: *area },
        })
    }
}

/// `offset-rotate`: an angle in degrees, added to the direction of the path when `auto`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Turn {
    pub auto: bool,
    pub angle: f32,
}

impl Turn {
    pub(crate) fn css(self) -> String {
        match self {
            Turn { auto: true, angle: 0.0 } => "auto".into(),
            Turn { auto: true, angle } => format!("auto {}deg", number(angle)),
            Turn { angle, .. } => format!("{}deg", number(angle)),
        }
    }
}

impl Mix for Turn {
    fn mix(&self, to: &Turn, t: f32, _: &Mixer) -> Option<Turn> {
        (self.auto == to.auto).then(|| Turn { auto: self.auto, angle: self.angle + (to.angle - self.angle) * t })
    }
    fn pile(&self, under: &Turn, _: &Mixer) -> Option<Turn> {
        (self.auto == under.auto).then(|| Turn { auto: self.auto, angle: self.angle + under.angle })
    }
}
