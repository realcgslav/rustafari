//! Długości i przekształcenia w składni SVG.

use rf_css::{Units, values::Cur};
use rf_render::{IDENTITY, Matrix, mul};
pub use rf_render::{Numbers, path_data as path, points};

/// Atrybut `transform`. W odróżnieniu od CSS liczby nie mają jednostek, a obrót może mieć środek.
pub fn transform(s: &str) -> Matrix {
    let mut m = IDENTITY;
    let mut rest = s;
    while let Some((name, tail)) = rest.split_once('(') {
        let Some((args, tail)) = tail.split_once(')') else { break };
        rest = tail;
        let mut numbers = Numbers::new(args);
        let v: Vec<f32> = numbers.by_ref().collect();
        if !numbers.whole() {
            return IDENTITY;
        }
        let or = |i: usize, d: f32| v.get(i).copied().unwrap_or(d);
        let step = match (name.trim_matches(|c: char| c == ',' || c.is_whitespace()), v.len()) {
            ("translate", 1 | 2) => [1.0, 0.0, 0.0, 1.0, v[0], or(1, 0.0)],
            ("scale", 1 | 2) => [v[0], 0.0, 0.0, or(1, v[0]), 0.0, 0.0],
            ("rotate", 1 | 3) => {
                let (sin, cos) = v[0].to_radians().sin_cos();
                let (x, y) = (or(1, 0.0), or(2, 0.0));
                [cos, sin, -sin, cos, x - cos * x + sin * y, y - sin * x - cos * y]
            }
            ("skewX", 1) => [1.0, 0.0, v[0].to_radians().tan(), 1.0, 0.0, 0.0],
            ("skewY", 1) => [1.0, v[0].to_radians().tan(), 0.0, 1.0, 0.0, 0.0],
            ("matrix", 6) => [v[0], v[1], v[2], v[3], v[4], v[5]],
            // Jeden błąd unieważnia cały atrybut.
            _ => return IDENTITY,
        };
        m = mul(&m, &step);
    }
    m
}

/// Długość z atrybutu: liczba bez jednostki, jednostka CSS albo procent `base`.
pub fn length(s: &str, em: f32, base: f32) -> Option<f32> {
    // Prawie wszystkie atrybuty to zwykłe liczby.
    if let Ok(v) = s.trim().parse::<f32>() {
        return Some(v).filter(|v| v.is_finite());
    }
    let mut c = Cur::new(s, Units::new(em));
    c.number().or_else(|| c.len().map(|l| l.resolve(base))).filter(|v| c.done() && v.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn liczby() {
        let v: Vec<f32> = Numbers::new("1-2.5.5e1,-.25 +3e-1,7e").collect();
        assert_eq!(v, [1.0, -2.5, 5.0, -0.25, 0.3, 7.0]);
        assert_eq!(length("50%", 16.0, 80.0), Some(40.0));
        assert_eq!((length("2em", 10.0, 0.0), length(" 3 ", 0.0, 0.0), length("x", 0.0, 0.0), length("NaN", 0.0, 0.0)), (Some(20.0), Some(3.0), None, None));
    }

    #[test]
    fn dane_sciezki() {
        let p = |d: &str| path(d);
        assert_eq!(p("M1 2h3v4H1z"), p("m1,2 3,0 0 4L1 6Z"));
        assert_eq!(p("M0 0C1 1 2 1 3 0S5-1 6 0"), p("M0 0c1 1 2 1 3 0C4-1 5-1 6 0"));
        assert_eq!(p("M0 0Q1 1 2 0T4 0"), p("M0 0q1 1 2 0Q3-1 4 0"));
        assert_eq!(p("M0 0a5 5 0 016 6"), p("M0 0A5 5 0 0 1 6 6"));
        // Po zamknięciu rysowanie wraca do początku części.
        assert_eq!(p("M5 5h1v1zl2 2"), p("M5 5h1v1zM5 5L7 7"));
        // Błąd zostawia to, co było przed nim.
        assert_eq!(p("M0 0L5 5L6 x 9"), p("M0 0L5 5"));
        for d in ["", "L1 1", "x", "M", "M1", "zzz", "M0 0a", "M0 0A1 1 0 2 0 1 1"] {
            assert!(p(d).is_empty(), "{d}");
        }
    }

    #[test]
    fn przeksztalcenia() {
        let at = |s: &str, p| {
            let (x, y) = rf_render::apply(&transform(s), p);
            ((x * 100.0).round() / 100.0, (y * 100.0).round() / 100.0)
        };
        assert_eq!(at("translate(10) scale(2)", (1.0, 3.0)), (12.0, 6.0));
        assert_eq!(at("rotate(90 5,5)", (10.0, 5.0)), (5.0, 10.0));
        assert_eq!(at("matrix(1 0 0 1 4 5), skewX(45)", (1.0, 1.0)), (6.0, 6.0));
        assert_eq!(at("foo(1) scale() translate(1 1", (1.0, 1.0)), (1.0, 1.0));
    }
}
