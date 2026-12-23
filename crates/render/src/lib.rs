//! Malowanie: układ strony → lista poleceń w pikselach CSS → piksele ekranu.

mod hit;
mod list;
mod raster;
mod scroll;
mod shape;

pub use hit::Hit;
pub use list::{Item, List, build};
pub use raster::{Frame, Glyphs, Mark, View, render};
pub use scroll::{Clip, Motion, Scroll, thumb};
pub use shape::{Rect, Shape};

use std::sync::Arc;

/// Obraz w pamięci: piksele ARGB z kolorem przemnożonym przez alfę.
pub struct Pixels {
    pub w: u32,
    pub h: u32,
    pub data: Vec<u32>,
}

/// Dostęp do pobranych obrazów po adresie z CSS.
pub type Images<'a> = &'a dyn Fn(&str) -> Option<Arc<Pixels>>;
/// Obraz elementu zastępowanego, np. `<img>`.
pub type Replaced<'a> = &'a dyn Fn(rf_layout::Id) -> Option<Arc<Pixels>>;
