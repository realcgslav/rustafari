//! Koszt klatki animacji: `ruch KLATKI plik.html...`
//!
//! Rysuje klatki jedna za drugą, najszybciej jak się da, i podaje czas procesora wszystkich wątków na klatkę.

use rf_engine::{Frame, Glyphs, Loader, Page};
use rf_net::Url;
use rf_text::Fonts;
use std::time::Instant;

const SIZE: (usize, usize) = (1280, 800);

/// Czas procesora całego programu w milisekundach.
fn cpu() -> f64 {
    let tasks = std::fs::read_dir("/proc/self/task").into_iter().flatten().flatten();
    let spent = |t: std::fs::DirEntry| std::fs::read_to_string(t.path().join("schedstat")).ok()?.split(' ').next()?.parse::<f64>().ok();
    tasks.filter_map(spent).sum::<f64>() / 1e6
}

fn main() {
    rf_media::decoder::serve_if_asked();
    rf_pdf::serve_if_asked();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [count, files @ ..] = &args[..] else { panic!("użycie: ruch KLATKI plik.html...") };
    let count: u32 = count.parse().expect("liczba klatek");
    let (fonts, loader) = (Fonts::system(), Loader::new(|| {}));
    println!("{:28} {:>9} {:>9} {:>9} {:>9}", "strona", "ruch", "układ", "obraz", "zegar");
    for (turn, file) in files.iter().enumerate() {
        let path = std::path::Path::new(file).canonicalize().expect("plik HTML");
        let url = Url::parse(&format!("file://{}", path.display())).unwrap();
        let view = (SIZE.0 as f32, SIZE.1 as f32);
        let mut page = Page::load(turn as u64 + 1, &url, view, &fonts, &loader).expect("strona");
        let mut frame = Frame::new(SIZE.0, SIZE.1);
        let mut glyphs = Glyphs::default();
        page.paint(1.0, &fonts, &mut glyphs, &mut frame, None);
        let (mut spent, start) = ([0.0; 3], Instant::now());
        for _ in 0..count {
            let a = cpu();
            page.frame();
            let b = cpu();
            page.update(view, &fonts, Some(&loader));
            let c = cpu();
            page.paint(1.0, &fonts, &mut glyphs, &mut frame, None);
            let d = cpu();
            [b - a, c - b, d - c].iter().zip(&mut spent).for_each(|(v, s)| *s += v);
        }
        let n = count as f64;
        let name = path.file_stem().unwrap().to_string_lossy();
        println!("{name:28} {:>7.3}ms {:>7.3}ms {:>7.3}ms {:>7.3}ms", spent[0] / n, spent[1] / n, spent[2] / n, start.elapsed().as_secs_f64() * 1e3 / n);
    }
}
