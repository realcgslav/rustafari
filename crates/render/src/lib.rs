//! Malowanie: układ strony → lista poleceń w pikselach CSS → piksele ekranu.

mod crew;
mod damage;
mod data;
mod effect;
mod figure;
mod film;
mod offset;
pub mod graph;
mod haze;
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
pub use figure::{figure_path, outline};
pub use film::{Film, Player, Rows, Still};
pub use hit::Hit;
pub use list::{Effects, IDENTITY, Item, List, Matrix, Tiles, arrange, mul, nth, rearrange, roaming};
pub use offset::motion;
pub use space::{about, css_transform, flat, origin};
pub use path::{Path, Point, Stroke, apply};
pub use photo::{Decode, Photo, shrink};
pub use effect::{Effect, Mix, effects};
pub use raster::{Brush, Direct, Frame, Glyphs, HEAVY, Inner, Inside, Lid, Mark, Paint, Ramp, RampKind, Region, Seen, Shade, Shown, Spread, Surface, View, invert, pack, packed, plain, render, trace};
pub use scene::{Fill, Fit, Node, Picture, Pixels, Scene};
pub use scroll::{Clip, Motion, Scroll, thumb, wide};
pub use shape::{Rect, Shape};

/// Dostęp do pobranych obrazów po adresie z CSS.
pub type Images<'a> = &'a dyn Fn(&str) -> Option<Picture>;
/// Zasoby z dokumentu, do których prowadzi `url()`. Obszar to pudełko elementu we współrzędnych strony.
pub trait Defs {
    /// Dalsze adresy pochodzą ze stylu elementu `n`, więc identyfikatory szukane są najpierw w jego drzewie cienia.
    /// `zoom` is the one in effect on `n`: a unit of a clip or a mask is that many pixels.
    fn enter(&mut self, n: rf_dom::NodeId, zoom: f32);
    /// Kształt z `<clipPath>`.
    fn clip(&mut self, url: &str, area: &Rect) -> Option<Picture>;
    /// Treść `<mask>` i czy liczy się jej jasność zamiast alfy.
    fn mask(&mut self, url: &str, area: &Rect) -> Option<(Picture, bool)>;
    /// Filtr z `<filter>`.
    /// `reach` to prostokąt elementu razem z tym, co z niego wystaje, liczony od rogu `area`. `tainted` oznacza,
    /// że z obrazu elementu da się odczytać coś, co ma zostać ukryte przed stroną.
    fn filter(&mut self, url: &str, area: &Rect, reach: &Rect, tainted: bool) -> Option<graph::Program>;
}

/// Dokument bez żadnych zasobów.
impl Defs for () {
    fn enter(&mut self, _: rf_dom::NodeId, _: f32) {}

    fn clip(&mut self, _: &str, _: &Rect) -> Option<Picture> {
        None
    }

    fn mask(&mut self, _: &str, _: &Rect) -> Option<(Picture, bool)> {
        None
    }

    fn filter(&mut self, _: &str, _: &Rect, _: &Rect, _: bool) -> Option<graph::Program> {
        None
    }
}

/// Obraz elementu zastępowanego, np. `<img>`.
pub type Replaced<'a> = &'a dyn Fn(rf_layout::Id) -> Option<Picture>;
