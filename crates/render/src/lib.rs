//! Malowanie: układ strony → lista poleceń w pikselach CSS → piksele ekranu.

mod hit;
mod list;
mod path;
mod photo;
mod raster;
mod scene;
mod scroll;
mod shape;
mod widget;

pub use hit::Hit;
pub use list::{IDENTITY, Item, List, Matrix, build, css_transform, mul};
pub use path::{Path, Point, Stroke, apply};
pub use photo::{Decode, Photo, shrink};
pub use raster::{Frame, Glyphs, Mark, Ramp, RampKind, Seen, Spread, View, invert, render};
pub use scene::{Fill, Fit, Node, Picture, Pixels, Scene};
pub use scroll::{Clip, Motion, Scroll, thumb, wide};
pub use shape::{Rect, Shape};

/// Dostęp do pobranych obrazów po adresie z CSS.
pub type Images<'a> = &'a dyn Fn(&str) -> Option<Picture>;
/// Obraz elementu zastępowanego, np. `<img>`.
pub type Replaced<'a> = &'a dyn Fn(rf_layout::Id) -> Option<Picture>;
