//! A screenshot of a page without a window: `rustafari --shot ADDRESS file.png [width] [height] [scroll] [scale]`.

use crate::ui;
use rf_engine::{Act, Frame, Glyphs, Loader, Page, Request};
use rf_text::Fonts;
use std::time::{Duration, Instant};

pub fn run(a: &[String]) {
    let num = |i: usize, d: f32| a.get(i).and_then(|v| v.parse().ok()).unwrap_or(d);
    let (Some(url), Some(file)) = (a.first().and_then(|u| ui::address(u, ui::ENGINES[0].1)), a.get(1)) else {
        eprintln!("usage: rustafari --shot ADDRESS file.png [width] [height] [scroll] [scale]");
        std::process::exit(2);
    };
    let (w, h, scroll, scale) = (num(2, 1280.0), num(3, 800.0), num(4, 0.0), num(5, 1.0));
    let start = Instant::now();
    let loader = Loader::new(|| {});
    let fonts = Fonts::system();
    let mut page: Option<Page> = None;
    // A page may send us elsewhere at once: through `refresh` or from a script.
    let mut next: Option<Request> = Some(url.into());
    for turn in 1..10 {
        let Some(request) = next.take() else { break };
        let (url, from, refer) = (request.url.clone(), request.from.clone(), request.refer);
        loader.open(turn, request);
        page = loop {
            match loader.events.recv_timeout(Duration::from_secs(25)) {
                Ok(e) if e.page != turn => {}
                Ok(e) => break Page::from_event(e, &url, &loader),
                Err(_) => break None,
            }
        };
        let Some(p) = &mut page else { break };
        p.join_tab(1, 1, from.as_ref(), refer);
        p.ratio = scale;
        p.run((w, h), &fonts, &loader);
        let here = p.url.clone();
        let by_script = p.acts().into_iter().find_map(|a| match a {
            Act::Go { request, tab: false, .. } => Some(Request { from: Some(here.clone()), ..request }),
            _ => None,
        });
        next = by_script.or_else(|| p.refresh.take().filter(|r| r.0 == 0.0).map(|r| Request { from: Some(here), refer: p.refer, ..r.1.into() }));
    }
    let Some(mut page) = page else { return eprintln!("the page doesn't answer") };
    page.update((w, h), &fonts, None);
    let mut frame = Frame::new((w * scale) as usize, (h * scale) as usize);
    page.scroll_to((0.0, scroll));
    page.paint(scale, &fonts, &mut Glyphs::default(), &mut frame, None);
    let rgb: Vec<u8> = frame.px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
    match image::save_buffer(file, &rgb, frame.w as u32, frame.h as u32, image::ColorType::Rgb8) {
        Ok(()) => println!("{} | {} | height {:.0} | {:.1?}", page.title, page.url, page.height(), start.elapsed()),
        Err(e) => eprintln!("couldn't save: {e}"),
    }
}
