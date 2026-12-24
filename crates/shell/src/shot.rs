//! Zrzut strony bez okna: `rustafari --shot ADRES plik.png [szerokość] [wysokość] [przewinięcie] [skala]`.

use crate::ui;
use rf_engine::{Frame, Glyphs, Loader, Page};
use rf_text::Fonts;
use std::time::{Duration, Instant};

pub fn run(a: &[String]) {
    let num = |i: usize, d: f32| a.get(i).and_then(|v| v.parse().ok()).unwrap_or(d);
    let (Some(url), Some(file)) = (a.first().and_then(|u| ui::address(u)), a.get(1)) else {
        eprintln!("użycie: rustafari --shot ADRES plik.png [szerokość] [wysokość] [przewinięcie] [skala]");
        std::process::exit(2);
    };
    let (w, h, scroll, scale) = (num(2, 1280.0), num(3, 800.0), num(4, 0.0), num(5, 1.0));
    let start = Instant::now();
    let loader = Loader::new(|| {});
    let fonts = Fonts::system();
    let (mut url, mut turn) = (url, 1);
    loader.open(turn, url.clone().into());
    let mut page: Option<Page> = None;
    while page.as_ref().is_none_or(Page::loading) && start.elapsed() < Duration::from_secs(25) {
        let Ok(e) = loader.events.recv_timeout(Duration::from_secs(5)) else { break };
        match &mut page {
            None if e.page != turn => {}
            None => {
                page = Page::from_event(e, &url, &loader);
                if let Some((_, to)) = page.as_mut().and_then(|p| p.refresh.take()).filter(|r| r.0 == 0.0 && turn < 10) {
                    (page, turn, url) = (None, turn + 1, to);
                    loader.open(turn, url.clone().into());
                }
            }
            Some(p) => drop(p.accept(e, &loader)),
        }
        if let Some(p) = page.as_mut().filter(|p| p.styled()) {
            // Układ liczymy dopiero, gdy nic nie czeka w kolejce.
            while let Ok(e) = loader.events.try_recv() {
                p.accept(e, &loader);
            }
            p.update((w, h), &fonts, Some(&loader));
        }
    }
    let Some(mut page) = page else { return eprintln!("strona nie odpowiada") };
    page.update((w, h), &fonts, None);
    let mut frame = Frame { w: (w * scale) as usize, h: (h * scale) as usize, px: Vec::new() };
    page.scroll_to((0.0, scroll));
    page.paint(scale, &fonts, &mut Glyphs::default(), &mut frame, None);
    let rgb: Vec<u8> = frame.px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
    match image::save_buffer(file, &rgb, frame.w as u32, frame.h as u32, image::ColorType::Rgb8) {
        Ok(()) => println!("{} | {} | wysokość {:.0} | {:.1?}", page.title, page.url, page.height(), start.elapsed()),
        Err(e) => eprintln!("zapis nie powiódł się: {e}"),
    }
}
