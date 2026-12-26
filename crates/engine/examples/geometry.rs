//! Wypisuje prostokąt każdego elementu strony: `geometry ADRES SZEROKOŚĆ WYSOKOŚĆ`.
//!
//! Wiersz to `znacznik x y szer wys` albo `znacznik -`. Porównuje to z Chromium `tools/geometria.py`.

use rf_engine::{Loader, Page};
use rf_net::Url;
use rf_text::Fonts;

fn main() {
    rf_media::decoder::serve_if_asked();
    rf_pdf::serve_if_asked();
    let a: Vec<String> = std::env::args().collect();
    let size = |i: usize| a[i].parse::<f32>().expect("rozmiar okna");
    let url = Url::parse(&a[1]).expect("adres");
    let page = Page::load(1, &url, (size(2), size(3)), &Fonts::system(), &Loader::new(|| {})).expect("strona");
    let (doc, rects) = (page.document(), page.rects());
    for n in doc.descendants(rf_dom::NodeId::ROOT) {
        // Wnętrze SVG to osobny układ współrzędnych, a `<template>` Chromium zamienia na Shadow DOM.
        let inner = std::iter::successors(doc.parent(n), |&p| doc.parent(p)).any(|p| matches!(doc.tag(p), Some("svg" | "template")));
        let Some(tag) = doc.tag(n).filter(|t| *t != "template" && !inner) else { continue };
        match rects.get(&n) {
            Some([x, y, w, h]) => println!("{tag} {x:.2} {y:.2} {w:.2} {h:.2}"),
            None => println!("{tag} -"),
        }
    }
}
