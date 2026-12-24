//! Zrzut strony bez okna: `rustafari --shot ADRES plik.png [szerokość] [wysokość] [przewinięcie] [skala]`.

use crate::ui;
use rf_engine::{Act, Frame, Glyphs, Loader, Page, Request};
use rf_net::Url;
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
    let mut page: Option<Page> = None;
    // Strona może od razu odesłać gdzie indziej: przez `refresh` albo ze skryptu.
    let mut next: Option<(Request, Option<Url>)> = Some((url.into(), None));
    for turn in 1..10 {
        let Some((request, from)) = next.take() else { break };
        let url = request.url.clone();
        loader.open(turn, request);
        page = loop {
            match loader.events.recv_timeout(Duration::from_secs(25)) {
                Ok(e) if e.page != turn => {}
                Ok(e) => break Page::from_event(e, &url, &loader),
                Err(_) => break None,
            }
        };
        let Some(p) = &mut page else { break };
        p.join_tab(1, 1, from.as_ref());
        p.ratio = scale;
        p.run((w, h), &fonts, &loader);
        let here = p.url.clone();
        let by_script = p.acts().into_iter().find_map(|a| match a {
            Act::Go { request, tab: false, .. } => Some(Request { from: Some(here.clone()), ..request }),
            _ => None,
        });
        next = by_script.or_else(|| p.refresh.take().filter(|r| r.0 == 0.0).map(|r| r.1.into())).map(|r| (r, Some(here)));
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
