//! Obrazy: plik z pikselami albo rysunek wektorowy, który powstaje dopiero w rozmiarze z ekranu.

use crate::{
    list::{Matrix, mul},
    path::{Path, Stroke},
    photo::Photo,
    raster::{Ramp, Surface},
    shape::Rect,
};
use rf_css::Color;
use rf_layout::Natural;
use std::{rc::Rc, sync::Arc};

/// Gotowy obraz: piksele ARGB z kolorem przemnożonym przez alfę.
pub struct Pixels {
    pub w: u32,
    pub h: u32,
    pub data: Vec<u32>,
}

#[derive(Clone)]
pub enum Picture {
    Photo(Arc<Photo>),
    Scene(Rc<Scene>),
    /// Strona osadzona w ramce o tym numerze.
    Frame(u64),
    Canvas(Rc<Surface>),
}

impl Picture {
    pub fn natural(&self) -> Natural {
        match self {
            Picture::Photo(p) => Natural::fixed(p.w as f32, p.h as f32),
            Picture::Scene(s) => s.natural,
            Picture::Frame(_) => Natural::default(),
            Picture::Canvas(c) => Natural::fixed(c.w as f32, c.h as f32),
        }
    }
}

/// Rysunek wektorowy. Współrzędne są w jednostkach `view`, a bez niego w pikselach CSS.
#[derive(Default)]
pub struct Scene {
    pub nodes: Vec<Node>,
    pub natural: Natural,
    pub view: Option<Rect>,
    pub fit: Fit,
    /// Czy rysunek może wyjść poza swoje pudełko.
    pub overflow: bool,
    /// Tło całego pudełka, także poza `view`. Rysunek w treści strony ma je w zwykłym pudełku, więc tu jest puste.
    pub back: Option<Color>,
    /// Koszt rysowania, mniej więcej w punktach ścieżek.
    pub weight: usize,
}

/// `preserveAspectRatio`: wyrównanie jako ułamek wolnego miejsca albo `None` dla rozciągania.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fit {
    pub align: Option<(f32, f32)>,
    pub slice: bool,
}

impl Default for Fit {
    fn default() -> Self {
        Fit { align: Some((0.5, 0.5)), slice: false }
    }
}

impl Fit {
    /// Przekształcenie, które wpasowuje `view` w obszar `w` na `h`.
    pub fn matrix(&self, view: &Rect, w: f32, h: f32) -> Matrix {
        let (sx, sy) = (w / view.w(), h / view.h());
        let Some((ax, ay)) = self.align else { return [sx, 0.0, 0.0, sy, -view.x0 * sx, -view.y0 * sy] };
        let k = if self.slice { sx.max(sy) } else { sx.min(sy) };
        [k, 0.0, 0.0, k, (w - view.w() * k) * ax - view.x0 * k, (h - view.h() * k) * ay - view.y0 * k]
    }
}

impl Scene {
    /// Przekształcenie do pudełka `w` na `h` pikseli CSS o lewym górnym rogu w zerze.
    pub fn matrix(&self, w: f32, h: f32) -> Matrix {
        self.view.map_or(crate::list::IDENTITY, |v| self.fit.matrix(&v, w, h))
    }
}

pub enum Node {
    Path { path: Path, matrix: Matrix, even_odd: bool, crisp: bool, stroke: Option<Stroke>, fill: Fill },
    /// Obraz w prostokącie o rozmiarze `size` i początku w zerze.
    Image { picture: Picture, size: (f32, f32), matrix: Matrix },
    /// Grupa malowana osobno, a potem nakładana z przezroczystością i maską.
    Group { nodes: Vec<Node>, opacity: f32, mask: Option<(Vec<Node>, bool)> },
}

#[derive(Clone)]
pub enum Fill {
    Color(Color),
    /// Gradient, przezroczystość i przekształcenie z układu gradientu do układu ścieżki.
    Ramp(Arc<Ramp>, f32, Matrix),
}

impl Node {
    /// Dokłada przekształcenie z zewnątrz.
    pub fn transform(&mut self, m: &Matrix) {
        match self {
            Node::Path { matrix, .. } | Node::Image { matrix, .. } => *matrix = mul(m, matrix),
            Node::Group { nodes, mask, .. } => {
                nodes.iter_mut().chain(mask.iter_mut().flat_map(|m| &mut m.0)).for_each(|n| n.transform(m));
            }
        }
    }
}
