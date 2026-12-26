//! Paints pages of a PDF file as the browser would: `page FILE OUT_DIRECTORY SCALE [FIRST [LAST]]`. `text` as the directory prints the text.

use rf_pdf::{News, Reader, Target, View};
use std::{io::Write, sync::mpsc::channel, time::Instant};

fn main() {
    rf_pdf::serve_if_asked();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (file, out) = (&args[0], &args[1]);
    let scale: f32 = args[2].parse().unwrap();
    let nth = |i: usize| args.get(i).and_then(|a| a.parse::<u32>().ok());
    let (tx, rx) = channel();
    let start = Instant::now();
    let (r, b) = match Reader::open(std::fs::read(file).unwrap().into()) {
        Ok(o) => o,
        Err(e) => return println!("{file}: {e:?}"),
    };
    r.start(move || _ = tx.send(()));
    println!("{file}: {:?}, {} pages, {:.0} ms", b.title, b.pages.len(), start.elapsed().as_secs_f32() * 1e3);
    let pages = nth(3).unwrap_or(0)..=nth(4).or(nth(3)).unwrap_or(0).min(b.pages.len() as u32 - 1);
    let mut left = pages.clone().count();
    let size = |n: u32| ((b.pages[n as usize].0 * scale).round().max(1.0) as u32, (b.pages[n as usize].1 * scale).round().max(1.0) as u32);
    if out == "text" {
        r.read(pages);
    } else {
        r.draw(pages.map(|page| View { page, full: size(page), part: [0, 0, size(page).0, size(page).1] }));
    }
    while left > 0 {
        rx.recv().unwrap();
        for n in r.news() {
            left -= 1;
            match n {
                News::Whole(_) => {}
                News::Sheet(n, s) => {
                    for l in &s.lines {
                        println!("{n} {:?} {:.1} {:?} {}", l.at, l.size, l.look, l.words.iter().map(|w| &*w.text).collect::<String>());
                    }
                    for l in &s.links {
                        println!("{n} link {:?} {}", l.place, match &l.to { Target::Url(u) => u.clone(), Target::Page(p, y) => format!("page {p} at {y}") });
                    }
                }
                News::Picture(v, None) => println!("page {} failed, {:.0} ms", v.page, start.elapsed().as_secs_f32() * 1e3),
                News::Picture(v, Some(p)) => {
                    println!("page {} {}x{}, {:.0} ms", v.page, p.w, p.h, start.elapsed().as_secs_f32() * 1e3);
                    let name = std::path::Path::new(file).file_stem().unwrap().to_string_lossy().into_owned();
                    let mut f = std::fs::File::create(format!("{out}/{name}-{}.ppm", v.page)).unwrap();
                    write!(f, "P6 {} {} 255\n", p.w, p.h).unwrap();
                    f.write_all(&p.data.iter().flat_map(|c| [(c >> 16) as u8, (c >> 8) as u8, *c as u8]).collect::<Vec<u8>>()).unwrap();
                }
            }
        }
    }
    if let Some(id) = r.process() {
        let status = std::fs::read_to_string(format!("/proc/{id}/status")).unwrap_or_default();
        status.lines().filter(|l| l.starts_with("VmHWM") || l.starts_with("VmRSS")).for_each(|l| println!("{l}"));
    }
}
