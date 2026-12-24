//! Malowanie: układ strony → lista poleceń w pikselach CSS → piksele ekranu.

mod damage;
mod data;
mod effect;
mod figure;
mod hit;
mod list;
mod path;
mod photo;
mod raster;
mod reach;
mod scene;
mod scroll;
mod shape;
mod space;
mod widget;

pub use damage::Patch;
pub use data::{Numbers, path_data, points};
pub use figure::outline;
pub use hit::Hit;
pub use list::{Effects, IDENTITY, Item, List, Matrix, build, mul};
pub use space::{about, css_transform, flat, origin};
pub use path::{Path, Point, Stroke, apply};
pub use photo::{Decode, Photo, shrink};
pub use effect::Mix;
pub use raster::{Brush, Frame, Glyphs, Inner, Inside, Mark, Paint, Ramp, RampKind, Region, Seen, Shade, Spread, Surface, View, invert, pack, packed, plain, render, trace};
pub use scene::{Fill, Fit, Node, Picture, Pixels, Scene};
pub use scroll::{Clip, Motion, Scroll, thumb, wide};
pub use shape::{Rect, Shape};

/// Dostęp do pobranych obrazów po adresie z CSS.
pub type Images<'a> = &'a dyn Fn(&str) -> Option<Picture>;
/// Obraz elementu zastępowanego, np. `<img>`.
pub type Replaced<'a> = &'a dyn Fn(rf_layout::Id) -> Option<Picture>;
