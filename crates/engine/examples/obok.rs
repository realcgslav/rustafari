//! Porównanie wyglądu z Chromium: ten sam plik HTML w obu silnikach i trzy obrazy obok siebie (my, Chromium, różnica).
//!
//! `obok KATALOG_ROBOCZY plik.html...`
//!
//! Chromium działa z Flatpaka, bez okna i z profilem w katalogu roboczym. Jego zrzut zostaje na następny raz,
//! dopóki plik HTML się nie zmieni.

use rf_engine::{Frame, Glyphs, Loader, Page};
use rf_net::Url;
use rf_text::Fonts;
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const SIZE: (usize, usize) = (800, 600);
/// Tyle dodatkowej wysokości okna zabiera Chromium bez okna na swój interfejs.
const CHROME: usize = 87;

fn main() {
    rf_media::decoder::serve_if_asked();
    rf_pdf::serve_if_asked();
    let args: Vec<PathBuf> = std::env::args().skip(1).map(PathBuf::from).collect();
    let [work, files @ ..] = &args[..] else { panic!("użycie: obok KATALOG_ROBOCZY PLIKI...") };
    std::fs::create_dir_all(work).expect("katalog roboczy");
    let work = work.canonicalize().expect("katalog roboczy");
    let (fonts, loader) = (Fonts::system(), Loader::new(|| {}));
    for (turn, file) in files.iter().enumerate() {
        let file = file.canonicalize().expect("plik HTML");
        let name = file.file_stem().unwrap().to_string_lossy().into_owned();
        let url = format!("file://{}", file.display());
        let shot = work.join(format!("{name}.chromium.png"));
        let time = |p: &Path| p.metadata().and_then(|m| m.modified()).ok();
        if time(&shot) < time(&file) {
            chromium(&work, &shot, &file, &url);
        }
        let mut frame = Frame::new(SIZE.0, SIZE.1);
        let mut page = Page::load(turn as u64 + 1, &Url::parse(&url).unwrap(), (SIZE.0 as f32, SIZE.1 as f32), &fonts, &loader).expect("strona");
        page.paint(1.0, &fonts, &mut Glyphs::default(), &mut frame, None);
        let Ok(wanted) = image::open(&shot).map(|i| i.to_rgb8()) else {
            println!("{name:30} brak zrzutu z Chromium");
            continue;
        };
        let mut far = 0;
        let pair = |x: u32, y: u32| {
            let p = frame.px[y as usize * SIZE.0 + x as usize];
            let own = [(p >> 16) as u8, (p >> 8) as u8, p as u8];
            (own, wanted.get_pixel_checked(x, y).map_or([255, 0, 255], |p| p.0))
        };
        let image = image::RgbImage::from_fn(SIZE.0 as u32 * 3, SIZE.1 as u32, |x, y| {
            let (part, x) = (x as usize / SIZE.0, x % SIZE.0 as u32);
            let (own, other) = pair(x, y);
            image::Rgb(match part {
                0 => own,
                1 => other,
                _ => {
                    let d = (0..3).map(|i| own[i].abs_diff(other[i])).max().unwrap();
                    far += (d > 32) as usize;
                    [255 - d; 3]
                }
            })
        });
        image.save(work.join(format!("{name}.png"))).expect("zapis obrazu");
        println!("{name:30} {far:7} px różnicy");
    }
}

fn chromium(work: &Path, shot: &Path, file: &Path, url: &str) {
    let _ = std::fs::remove_file(shot);
    let access = |p: &Path| format!("--filesystem={}", p.display());
    let status = Command::new("flatpak")
        .args(["run", &access(work), &access(file.parent().unwrap()), "org.chromium.Chromium", "--headless=new"])
        .arg(format!("--user-data-dir={}", work.join("profil").display()))
        .args(["--disable-gpu", "--hide-scrollbars", "--no-first-run", "--disable-extensions", "--disable-sync", "--disable-lcd-text"])
        .arg(format!("--window-size={},{}", SIZE.0, SIZE.1 + CHROME))
        .arg(format!("--screenshot={}", shot.display()))
        .arg(url)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if !status.is_ok_and(|s| s.success()) {
        eprintln!("Chromium nie zapisał {}", shot.display());
    }
}
