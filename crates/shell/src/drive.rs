//! Sterowanie przeglądarką bez okna: `rustafari --steruj [SZERxWYS[@SKALA]]` czyta polecenia ze standardowego wejścia.
//! Te same polecenia prowadzą testy.

use crate::{
    browser::{Browser, Want},
    system::{self, Dirs},
    ui,
};
use rf_engine::{Key, Loader, Mods};
use std::{
    io::BufRead,
    time::{Duration, Instant},
};

pub struct Driver {
    pub browser: Browser,
    pub px: Vec<u32>,
    pub clipboard: String,
    /// What the browser asked the window to do.
    pub window: Vec<Want>,
}

const HELP: &str = "polecenia: open ADRES | wait | move CEL | click CEL | dblclick CEL | tripleclick CEL | middle CEL | drag X Y X Y | wheel DY [X Y] | flick DY [X Y]
  | type TEKST | key [Ctrl+][Shift+][Alt+]KLAWISZ | paste TEKST | size SZER WYS | shot plik.png | state | js KOD | clipboard | sleep | mem | watch SEKUNDY | time N POLECENIE [; POLECENIE]
CEL to X Y w oknie albo #identyfikator elementu";

pub fn run(args: &[String]) {
    let (size, scale) = args.first().map_or(("1280x800", "1"), |a| a.split_once('@').unwrap_or((a, "1")));
    let num = |s: &str, d: f32| s.parse().unwrap_or(d);
    let (w, h) = size.split_once('x').unwrap_or(("1280", "800"));
    let mut d = Driver::new((num(w, 1280.0), num(h, 800.0)), num(scale, 1.0), Dirs::given());
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        match d.run(&line) {
            Ok(s) if s.is_empty() => {}
            Ok(s) => println!("{s}"),
            Err(e) => {
                eprintln!("{line}: {e}");
                std::process::exit(1);
            }
        }
    }
    d.browser.finish();
}

impl Driver {
    /// Kolor piksela okna.
    #[cfg(test)]
    pub fn pixel(&self, (x, y): (f32, f32)) -> u32 {
        self.px[y as usize * self.browser.pixels().0 + x as usize] & 0x00FF_FFFF
    }

    pub fn new(size: (f32, f32), scale: f32, dirs: Dirs) -> Driver {
        let mut browser = Browser::new(Loader::new(|| {}), dirs);
        browser.resize(size, scale);
        let mut d = Driver { browser, px: vec![], clipboard: String::new(), window: vec![] };
        d.draw();
        d
    }

    /// Obsługuje to, co w oknie robi pętla zdarzeń.
    fn draw(&mut self) {
        for want in std::mem::take(&mut self.browser.wants) {
            match want {
                Want::MoveWindow | Want::Maximize | Want::WindowMenu => self.window.push(want),
                Want::Copy(s) => self.clipboard = s,
                Want::Paste => self.browser.paste(&self.clipboard.clone()),
            }
        }
        self.browser.settle();
        let (w, h) = self.browser.pixels();
        self.px.resize(w * h, 0);
        self.browser.draw(&mut self.px, 1);
    }

    fn wait(&mut self) -> Result<(), String> {
        let start = Instant::now();
        loop {
            self.browser.receive();
            self.browser.tick(Instant::now());
            self.draw();
            if self.browser.idle() {
                self.browser.tick(Instant::now());
                return Ok(());
            }
            if start.elapsed() > Duration::from_secs(25) {
                return Err("strona nie wczytała się w 25 s".into());
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Zostawia stronę samą sobie, jak pętla zdarzeń okna przy 60 klatkach na sekundę, i liczy, ile to kosztuje.
    fn watch(&mut self, secs: f32) -> String {
        let (start, before) = (Instant::now(), system::cpu());
        let (mut frames, mut wakes) = (0, 0);
        while start.elapsed().as_secs_f32() < secs {
            let now = Instant::now();
            self.browser.receive();
            self.browser.tick(now);
            let next = if self.browser.needs_draw() {
                self.draw();
                frames += 1;
                now + Duration::from_micros(16_667)
            } else {
                self.browser.wake_at().unwrap_or(now + Duration::from_secs(1))
            };
            wakes += 1;
            std::thread::sleep(next.saturating_duration_since(Instant::now()).clamp(Duration::from_millis(1), Duration::from_secs(1)));
        }
        let (time, spent) = (start.elapsed().as_secs_f32(), system::cpu().zip(before).map_or(0.0, |(a, b)| a - b));
        format!("{:.0} klatek/s, {:.0} pobudek/s, procesor {:.2}% rdzenia", frames as f32 / time, wakes as f32 / time, spent / time * 100.0)
    }

    fn target(&self, words: &[&str]) -> Result<(f32, f32), String> {
        if let Some(id) = words.first().and_then(|w| w.strip_prefix('#')) {
            return self.browser.locate(id).ok_or(format!("nie ma na ekranie elementu {id}"));
        }
        match words {
            [x, y, ..] => Ok((x.parse().map_err(|_| "zły X")?, y.parse().map_err(|_| "zły Y")?)),
            _ => Err("brak celu".into()),
        }
    }

    fn click(&mut self, at: (f32, f32), times: usize, middle: bool) {
        self.browser.moved(at);
        self.browser.last = None;
        for _ in 0..times {
            self.browser.press(middle);
            self.draw();
            self.browser.release(middle);
            self.draw();
        }
    }

    /// Wykonuje polecenie i odświeża obraz.
    pub fn run(&mut self, line: &str) -> Result<String, String> {
        let (cmd, rest) = line.trim_start().split_once(' ').unwrap_or((line.trim(), ""));
        let words: Vec<&str> = rest.split_whitespace().collect();
        let mut out = String::new();
        match cmd {
            "" | "#" => {}
            "open" => {
                self.browser.open(ui::address(rest).ok_or("zły adres")?.into());
                self.wait()?;
            }
            "wait" => self.wait()?,
            "move" => self.browser.moved(self.target(&words)?),
            "click" => self.click(self.target(&words)?, 1, false),
            "dblclick" => self.click(self.target(&words)?, 2, false),
            "tripleclick" => self.click(self.target(&words)?, 3, false),
            "middle" => self.click(self.target(&words)?, 1, true),
            "drag" => {
                let (from, to) = (self.target(&words)?, self.target(words.get(2..).unwrap_or_default())?);
                self.browser.moved(from);
                self.browser.last = None;
                self.browser.press(false);
                self.browser.moved(((from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0));
                self.draw();
                self.browser.moved(to);
                self.browser.release(false);
            }
            "wheel" => {
                if words.len() > 1 {
                    self.browser.moved(self.target(&words[1..])?);
                }
                self.browser.wheel(0.0, words.first().and_then(|w| w.parse().ok()).ok_or("zły DY")?, false);
            }
            // A quick touchpad gesture. DY is how far the fingers travel, in ten movements 8 ms apart.
            "flick" => {
                if words.len() > 1 {
                    self.browser.moved(self.target(&words[1..])?);
                }
                let dy: f32 = words.first().and_then(|w| w.parse().ok()).ok_or("bad DY")?;
                let start = Instant::now();
                for i in 0..10 {
                    self.browser.slide((0.0, dy / 10.0), start + Duration::from_millis(i * 8));
                }
                self.browser.lift(start + Duration::from_millis(80));
            }
            "type" => {
                for c in rest.chars() {
                    self.browser.key(Key::Text(c.into()));
                    self.browser.key_up(&Key::Text(c.into()));
                    self.draw();
                }
            }
            "paste" => self.browser.paste(rest),
            "key" => self.key(rest)?,
            "size" => {
                let (w, h) = self.target(&words)?;
                self.browser.resize((w, h), 1.0);
            }
            "sleep" => self.browser.sleep_now(),
            "state" => out = self.browser.state(),
            "js" => out = self.browser.eval(rest)?,
            "clipboard" => out = self.clipboard.clone(),
            "mem" => {
                let images = self.browser.page().map_or(0, |p| p.decoded());
                out = format!("PSS {} KB, w tym obrazy {} KB", system::memory().unwrap_or(0), images >> 10);
            }
            "watch" => out = self.watch(rest.parse().map_err(|_| "watch SEKUNDY")?),
            "time" => {
                let (n, line) = rest.split_once(' ').ok_or("time N POLECENIE")?;
                let mut times: Vec<f32> = Vec::new();
                for _ in 0..n.parse::<usize>().map_err(|_| "zła liczba")?.max(1) {
                    for step in line.split(" ; ") {
                        let t = Instant::now();
                        self.run(step)?;
                        times.push(t.elapsed().as_secs_f32() * 1000.0);
                    }
                }
                times.sort_by(f32::total_cmp);
                return Ok(format!("{line}: mediana {:.2} ms, najgorzej {:.2} ms", times[times.len() / 2], times[times.len() - 1]));
            }
            "shot" => {
                self.draw();
                self.save(rest)?;
            }
            _ => return Err(HELP.into()),
        }
        self.draw();
        Ok(out)
    }

    fn key(&mut self, s: &str) -> Result<(), String> {
        let (mut mods, mut name) = (Mods::default(), s.trim());
        while let Some((m, rest)) = name.split_once('+').filter(|p| !p.1.is_empty()) {
            match m {
                "Ctrl" => mods.ctrl = true,
                "Shift" => mods.shift = true,
                "Alt" => mods.alt = true,
                _ => return Err(format!("nieznany modyfikator {m}")),
            }
            name = rest;
        }
        let key = match name {
            "Enter" => Key::Enter,
            "Tab" => Key::Tab,
            "Escape" => Key::Escape,
            "Backspace" => Key::Backspace,
            "Delete" => Key::Delete,
            "Left" => Key::Left,
            "Right" => Key::Right,
            "Up" => Key::Up,
            "Down" => Key::Down,
            "Home" => Key::Home,
            "End" => Key::End,
            "PageUp" => Key::PageUp,
            "PageDown" => Key::PageDown,
            "Space" => Key::Text(" ".into()),
            c => Key::Text(c.to_lowercase()),
        };
        self.browser.mods = mods;
        self.browser.key(key.clone());
        self.browser.key_up(&key);
        self.browser.mods = Mods::default();
        Ok(())
    }

    fn save(&self, file: &str) -> Result<(), String> {
        let (w, h) = self.browser.pixels();
        let rgb: Vec<u8> = self.px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
        image::save_buffer(file, &rgb, w as u32, h as u32, image::ColorType::Rgb8).map_err(|e| e.to_string())
    }
}
