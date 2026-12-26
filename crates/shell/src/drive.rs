//! Driving the browser without a window: `rustafari --drive [WIDTHxHEIGHT[@SCALE]]` reads commands from standard input.
//! The tests use the same commands.

use crate::{
    browser::{Browser, Want},
    meanwhile, menu,
    system::{self, Dirs},
    ui,
};
use rf_engine::{COPY, Freight, Key, LINK, Load, Loader, MOVE, Mods, Page};
use std::{
    cell::RefCell,
    io::BufRead,
    rc::Rc,
    sync::{
        Arc,
        atomic::Ordering,
        mpsc::{Receiver, RecvTimeoutError, channel, sync_channel},
    },
    time::{Duration, Instant},
};

pub struct Driver {
    pub browser: Browser,
    pub px: Vec<u32>,
    pub clipboard: String,
    copied: Load,
    marked: String,
    /// What the browser asked the window to do.
    pub window: Vec<Want>,
    /// Rings when something is ready in the background, like the event that wakes a window.
    bell: Receiver<()>,
}

/// What `ride` measures, in milliseconds.
struct Ride {
    px: Vec<u32>,
    /// Movements that came during a layout, over something that has to wait for its end.
    late: Vec<Instant>,
    /// Movements that no frame has shown yet.
    moved: Vec<Instant>,
    waits: Vec<f32>,
    gaps: Vec<f32>,
    last: Instant,
    /// Where the page was in the last frame.
    place: f32,
    /// How many letters have been typed.
    typed: usize,
}

/// What the reader in `ride` does.
enum Hand {
    Wheel(f32),
    Key(Key),
    Text(Vec<char>),
}

const HELP: &str = "commands: open ADDRESS | visit ADDRESS | wait | move TARGET | click TARGET | dblclick TARGET | tripleclick TARGET | middle TARGET | right TARGET | drag TARGET TARGET | pull TARGET TARGET | release
  | bring TARGET FILES or TEXT | drop | leave
  | wheel DY [X Y] | flick DY [X Y] | roll DY FRAMES | ride DY SECONDS | hold KEY SECONDS | write TEXT | swipe DX [X Y] | pinch DY [FRAMES] | type TEXT | key [Ctrl+][Shift+][Alt+]KEY | paste TEXT | size WIDTH HEIGHT | fill [off] | dark | light | shot file.png | state | js CODE
  | clipboard | sleep | crash | mem | watch SECONDS | time N COMMAND [; COMMAND]
TARGET is X Y in the window or #id of an element";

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
    /// Colour of a pixel of the window.
    #[cfg(test)]
    pub fn pixel(&self, (x, y): (f32, f32)) -> u32 {
        self.px[y as usize * self.browser.pixels().0 + x as usize] & 0x00FF_FFFF
    }

    pub fn new(size: (f32, f32), scale: f32, dirs: Dirs) -> Driver {
        let (ring, bell) = sync_channel(1);
        rf_engine::on_pause(meanwhile::pause);
        rf_engine::on_show(meanwhile::show);
        rf_engine::on_ask(meanwhile::ask);
        rf_engine::on_reader(meanwhile::reader);
        rf_engine::on_release(system::trim_memory);
        let mut browser = Browser::new(Loader::new(move || _ = ring.try_send(())), dirs);
        browser.resize(size, scale);
        let mut d = Driver { browser, px: vec![], clipboard: String::new(), copied: Load::default(), marked: String::new(), window: vec![], bell };
        d.draw();
        d
    }

    /// Does what the event loop does in a window.
    pub fn draw(&mut self) {
        for want in std::mem::take(&mut self.browser.wants) {
            match want {
                Want::MoveWindow | Want::Maximize | Want::WindowMenu | Want::Fullscreen | Want::NewWindow | Want::Minimize | Want::Launch(_) | Want::Reveal(_) => self.window.push(want),
                Want::Copy(l) => (self.clipboard, self.copied) = (l.text("text/plain").unwrap_or_default().to_owned(), l),
                Want::Mark(s) => self.marked = s,
                Want::PasteAndGo => self.browser.go_to(&self.clipboard.clone()),
                Want::Paste if self.copied.text("text/plain") == Some(&*self.clipboard) => self.browser.paste(self.copied.clone()),
                Want::Paste => self.browser.paste(Load::plain(&self.clipboard)),
                Want::PasteMarked => self.browser.paste(Load::plain(&self.marked)),
                // Nobody else carries it here, so the browser does.
                Want::Drag(_) => {}
            }
        }
        self.browser.settle();
        self.show();
    }

    /// One frame as a window would show it, in the middle of whatever moves.
    fn show(&mut self) {
        if self.browser.is_covered() {
            return;
        }
        self.browser.animate();
        let (w, h) = self.browser.pixels();
        self.px.resize(w * h, 0);
        self.browser.draw(&mut self.px, 1);
    }

    fn wait(&mut self) -> Result<(), String> {
        let start = Instant::now();
        loop {
            self.browser.tick(Instant::now());
            self.draw();
            if self.browser.idle() {
                self.browser.tick(Instant::now());
                return Ok(());
            }
            if start.elapsed() > Duration::from_secs(25) {
                return Err("the page didn't load within 25 s".into());
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Leaves the page to itself, like the window's event loop at 60 frames a second, and counts what it costs.
    fn watch(&mut self, secs: f32) -> String {
        let (start, before) = (Instant::now(), system::cpu());
        let (mut frames, mut wakes) = (0, 0);
        while start.elapsed().as_secs_f32() < secs {
            let now = Instant::now();
            self.browser.tick(now);
            let next = if self.browser.needs_draw() {
                self.draw();
                frames += 1;
                now + Duration::from_micros(16_667)
            } else {
                self.browser.wake_at().unwrap_or(now + Duration::from_secs(1))
            };
            wakes += 1;
            _ = self.bell.recv_timeout(next.saturating_duration_since(Instant::now()).min(Duration::from_secs(1)));
        }
        let (time, spent) = (start.elapsed().as_secs_f32(), system::cpu().zip(before).map_or(0.0, |(a, b)| a - b));
        format!("{:.0} frames/s, {:.0} wake-ups/s, {:.2}% of a core", frames as f32 / time, wakes as f32 / time, spent / time * 100.0)
    }

    /// Moves the fingers by `dy` in every frame, 60 times a second like a window, and says how long the frames took and how often
    /// a picture was missing.
    fn roll(&mut self, dy: f32, frames: usize) -> String {
        let (mut times, mut empty) = (Vec::new(), 0);
        for _ in 0..frames {
            let start = Instant::now();
            // As in a window: whatever the reader did during the last frame, however long it took, comes before the clock.
            self.browser.wheel(0.0, dy, true);
            self.browser.tick(start);
            self.show();
            times.push(start.elapsed().as_secs_f32() * 1000.0);
            empty += usize::from(self.browser.page().is_some_and(|p| p.missing()));
            std::thread::sleep((start + Duration::from_micros(16_667)).saturating_duration_since(Instant::now()));
        }
        let slow = times.iter().filter(|t| **t > 8.0).count();
        times.sort_by(f32::total_cmp);
        let at = |part: f32| times[((times.len() - 1) as f32 * part) as usize];
        format!("median {:.1} ms, 95% {:.1} ms, worst {:.1} ms, {slow} of {frames} over 8 ms, a picture missing in {empty}", at(0.5), at(0.95), at(1.0))
    }

    /// A reader who goes on whatever the browser is doing: `count` movements, one every `pace`. Says how long the reader waits for
    /// each to be seen, which is what `roll` can't tell: there the fingers wait for the browser.
    fn ride(&mut self, hand: Hand, pace: Duration, count: u32) -> String {
        const STEP: Duration = Duration::from_micros(16_667);
        let (start, before) = (Instant::now(), system::cpu());
        let (fingers, moves) = channel();
        let waiting = self.browser.meanwhile.waiting.clone();
        // A screen asks for the next picture also between two movements, and that wakes a browser busy with a script.
        let (riding, asks) = (Arc::new(()), waiting.clone());
        let over = Arc::downgrade(&riding);
        std::thread::spawn(move || {
            while over.strong_count() > 0 {
                asks.store(true, Ordering::Relaxed);
                std::thread::sleep(STEP);
            }
        });
        std::thread::spawn(move || {
            for i in 0..count {
                let at = start + pace * i;
                std::thread::sleep(at.saturating_duration_since(Instant::now()));
                if fingers.send(at).is_err() {
                    return;
                }
                waiting.store(true, Ordering::Relaxed);
            }
        });
        rf_net::trace(None, || "ride".into());
        let ride = Rc::new(RefCell::new(Ride { px: std::mem::take(&mut self.px), late: vec![], moved: vec![], waits: vec![], gaps: vec![], last: start, place: 0.0, typed: 0 }));
        let mine = ride.clone();
        let serve = move |b: &mut Browser, moves: Vec<Instant>| {
            ride.borrow_mut().late.extend(moves);
            let wait = match &hand {
                Hand::Wheel(_) => b.glancing() && !b.can_glance(),
                Hand::Key(k) => b.glancing() && !b.can_glance_key(k),
                Hand::Text(_) => false,
            };
            if wait {
                b.meanwhile.waiting.store(true, Ordering::Relaxed);
                return;
            }
            // Letters go through the page's scripts, one after another.
            let letters = matches!(hand, Hand::Text(_));
            let moves = if letters && b.in_script() { vec![] } else { std::mem::take(&mut ride.borrow_mut().late) };
            for &at in &moves {
                match &hand {
                    Hand::Wheel(dy) => b.wheel(0.0, *dy, true),
                    Hand::Key(k) => b.key(k.clone()),
                    Hand::Text(t) => {
                        let k = Key::Text(t[ride.borrow().typed].into());
                        ride.borrow_mut().typed += 1;
                        // It may be on the screen before the page is done with it.
                        ride.borrow_mut().moved.push(at);
                        b.key(k.clone());
                        b.key_up(&k);
                    }
                }
            }
            let queued = matches!(hand, Hand::Key(_)) && b.in_script();
            if !b.needs_draw() && !queued {
                // The page has come to its end, and nobody waits for a picture that is the same.
                if !moves.is_empty() {
                    rf_net::trace(None, || "shown".into());
                    ride.borrow_mut().last = Instant::now();
                }
                return;
            }
            // Whichever frame comes first shows them, also one in the middle of the scripts below.
            ride.borrow_mut().moved.extend(moves.into_iter().filter(|_| !letters));
            if !b.needs_draw() {
                return;
            }
            rf_net::trace(None, || if b.glancing() { "frame in a layout" } else if b.in_script() { "frame in a script" } else { "frame" }.into());
            b.animate();
            let ride = &mut *ride.borrow_mut();
            let (w, h) = b.pixels();
            ride.px.resize(w * h, 0);
            b.draw(&mut ride.px, 1);
            // A key may have to wait for a script, and then a frame shows nothing of it.
            let place = b.page().map_or(0.0, |p| p.scroll_y());
            if matches!(hand, Hand::Key(_)) && std::mem::replace(&mut ride.place, place) == place {
                return;
            }
            rf_net::trace(None, || "shown".into());
            let moved = std::mem::take(&mut ride.moved);
            if !moved.is_empty() {
                ride.waits.extend(moved.iter().map(|at| at.elapsed().as_secs_f32() * 1000.0));
                ride.gaps.push(std::mem::replace(&mut ride.last, Instant::now()).elapsed().as_secs_f32() * 1000.0);
            }
        };
        let told = |v: &[f32]| {
            let mut v = v.to_vec();
            v.sort_by(f32::total_cmp);
            let at = |part: f32| v.get((v.len().max(1) as f32 * part) as usize).or(v.last()).copied().unwrap_or(0.0);
            format!("median {:.1} ms, 95% {:.1} ms, worst {:.1} ms", at(0.5), at(0.95), at(1.0))
        };
        let moves = Rc::new(moves);
        let (serve, own) = (Rc::new(serve), moves.clone());
        let (desk, waiting) = (serve.clone(), self.browser.meanwhile.waiting.clone());
        self.browser.meanwhile.desk = Some(Rc::new(move |b, _| {
            waiting.store(false, Ordering::Relaxed);
            desk(b, own.try_iter().collect());
        }));
        loop {
            let now = Instant::now();
            let next = if self.browser.needs_draw() { now + Duration::from_millis(8) } else { self.browser.wake_at().map_or(now + STEP, |w| w.min(now + STEP)) };
            let mut list = match moves.recv_timeout(next.saturating_duration_since(now)) {
                Ok(at) => vec![at],
                Err(RecvTimeoutError::Timeout) => vec![],
                Err(_) => {
                    // What came during the last script.
                    serve(&mut self.browser, vec![]);
                    break;
                }
            };
            list.extend(moves.try_iter());
            self.browser.meanwhile.waiting.store(false, Ordering::Relaxed);
            serve(&mut self.browser, list);
            self.browser.tick(Instant::now());
        }
        drop(riding);
        rf_net::trace(None, || "ride over".into());
        self.browser.meanwhile.desk = None;
        let spent = system::cpu().zip(before).map_or(0.0, |(a, b)| a - b) / start.elapsed().as_secs_f32();
        let ride = &mut *mine.borrow_mut();
        let slow = ride.gaps.iter().filter(|g| **g > 20.0).count();
        let out = format!("wait {}; between frames {}, {slow} of {} over 20 ms; {:.0}% of a core", told(&ride.waits), told(&ride.gaps), ride.gaps.len(), spent * 100.0);
        self.px = std::mem::take(&mut ride.px);
        out
    }

    fn target(&self, words: &[&str]) -> Result<(f32, f32), String> {
        if let Some(id) = words.first().and_then(|w| w.strip_prefix('#')) {
            return self.browser.locate(id).ok_or(format!("no element {id} on the screen"));
        }
        match words {
            [x, y, ..] => Ok((x.parse().map_err(|_| "bad X")?, y.parse().map_err(|_| "bad Y")?)),
            _ => Err("no target".into()),
        }
    }

    fn click(&mut self, at: (f32, f32), times: usize, middle: bool) {
        self.browser.moved(at);
        // A hand is slower than a frame, so what appears under the mouse is there before the press.
        self.draw();
        self.browser.last = None;
        for _ in 0..times {
            self.browser.press(middle);
            self.draw();
            self.browser.release(middle);
            self.draw();
        }
    }

    /// Runs a command and refreshes the picture.
    pub fn run(&mut self, line: &str) -> Result<String, String> {
        let (cmd, rest) = line.trim_start().split_once(' ').unwrap_or((line.trim(), ""));
        let words: Vec<&str> = rest.split_whitespace().collect();
        let mut out = String::new();
        match cmd {
            "" | "#" => {}
            // `visit` goes on also when something on the page never finishes loading.
            "open" | "visit" => {
                self.browser.open(ui::address(rest, self.browser.engine()).ok_or("bad address")?.into());
                match self.wait() {
                    Err(e) if cmd == "visit" => out = e,
                    r => r?,
                }
            }
            "wait" => self.wait()?,
            "move" => self.browser.moved(self.target(&words)?),
            "click" => self.click(self.target(&words)?, 1, false),
            "dblclick" => self.click(self.target(&words)?, 2, false),
            "tripleclick" => self.click(self.target(&words)?, 3, false),
            "middle" => self.click(self.target(&words)?, 1, true),
            "right" => {
                self.browser.moved(self.target(&words)?);
                self.browser.press_right();
                self.browser.release_right();
            }
            "fill" => self.browser.fill(rest != "off"),
            "dark" | "light" => self.browser.recolor(cmd == "dark"),
            // Two fingers sideways, stopped halfway by a missing lift when DX ends with `~`.
            "swipe" => {
                if words.len() > 1 {
                    self.browser.moved(self.target(&words[1..])?);
                }
                let (dx, lift) = words.first().map(|w| w.strip_suffix('~').map_or((*w, true), |w| (w, false))).ok_or("bad DX")?;
                let dx: f32 = dx.parse().map_err(|_| "bad DX")?;
                for _ in 0..10 {
                    self.browser.slide((dx / 10.0, 0.0), Instant::now());
                }
                if lift {
                    self.browser.lift(Instant::now());
                }
            }
            "pinch" => {
                self.browser.mods.ctrl = true;
                if let Some(n) = words.get(1).and_then(|n| n.parse::<usize>().ok()) {
                    // The fingers stay down, so the page is still between two layouts.
                    let whole: f32 = words[0].parse().map_err(|_| "bad DY")?;
                    out = self.roll(whole / n.max(1) as f32, n.max(1));
                    self.browser.mods.ctrl = false;
                    return Ok(out);
                }
                for _ in 0..10 {
                    self.browser.slide((0.0, words.first().and_then(|w| w.parse::<f32>().ok()).ok_or("bad DY")? / 10.0), Instant::now());
                }
                self.browser.mods.ctrl = false;
                self.browser.lift(Instant::now());
            }
            // `pull` leaves the button down.
            "drag" | "pull" => {
                let next = if words.first().is_some_and(|w| w.starts_with('#')) { 1 } else { 2 };
                let (from, to) = (self.target(&words)?, self.target(words.get(next..).unwrap_or_default())?);
                self.browser.moved(from);
                self.browser.last = None;
                self.browser.press(false);
                self.browser.moved(((from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0));
                self.draw();
                self.browser.moved(to);
                if cmd == "drag" {
                    self.browser.release(false);
                }
            }
            "release" => self.browser.release(false),
            // Files or a text from another program, held over the window until `drop` or `leave`.
            "bring" => {
                let next = if words.first().is_some_and(|w| w.starts_with('#')) { 1 } else { 2 };
                let what = words.get(next..).unwrap_or_default();
                let mut f = Freight { allowed: COPY | MOVE | LINK, ..Freight::files(&what.iter().map(Into::into).collect::<Vec<_>>()) };
                if f.load.files.is_empty() {
                    let kind = if what.first().is_some_and(|w| w.starts_with("http")) { "text/uri-list" } else { "text/plain" };
                    f.load.texts.push((kind.into(), what.join(" ")));
                }
                self.browser.haul_in(f);
                out = self.browser.haul_to(self.target(&words)?).to_string();
            }
            "drop" => out = self.browser.haul_drop().to_string(),
            "leave" => self.browser.haul_leave(),
            "wheel" => {
                if words.len() > 1 {
                    self.browser.moved(self.target(&words[1..])?);
                }
                self.browser.wheel(0.0, words.first().and_then(|w| w.parse().ok()).ok_or("bad DY")?, false);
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
            "roll" => {
                let (dy, n) = rest.split_once(' ').ok_or("roll DY FRAMES")?;
                out = self.roll(dy.parse().map_err(|_| "bad DY")?, n.parse::<usize>().map_err(|_| "bad number")?.max(1));
            }
            "ride" => {
                let (dy, secs) = rest.split_once(' ').ok_or("ride DY SECONDS")?;
                let count = secs.parse::<f32>().map_err(|_| "bad number")? * 60.0;
                out = self.ride(Hand::Wheel(dy.parse().map_err(|_| "bad DY")?), Duration::from_micros(16_667), count as u32);
            }
            // A key held down repeats 30 times a second.
            "hold" => {
                let (key, secs) = rest.split_once(' ').ok_or("hold KEY SECONDS")?;
                let key = menu::keys(key).ok_or("bad KEY")?.1;
                let count = secs.parse::<f32>().map_err(|_| "bad number")? * 30.0;
                out = self.ride(Hand::Key(key), Duration::from_millis(33), count as u32);
            }
            // Eight letters a second, which is quick typing.
            "write" => out = self.ride(Hand::Text(rest.chars().collect()), Duration::from_millis(125), rest.chars().count() as u32),
            "type" => {
                for c in rest.chars() {
                    self.browser.key(Key::Text(c.into()));
                    self.browser.key_up(&Key::Text(c.into()));
                    self.draw();
                }
            }
            "paste" => self.browser.paste(Load::plain(rest)),
            "key" => self.key(rest)?,
            "size" => {
                let (w, h) = self.target(&words)?;
                self.browser.resize((w, h), 1.0);
            }
            "sleep" => self.browser.sleep_now(),
            // Another window lies on top of this one.
            "cover" => self.browser.cover(rest != "off"),
            "crash" => _ = self.browser.crashed(),
            "state" => out = self.browser.state(),
            "js" => out = self.browser.eval(rest)?,
            "clipboard" => out = self.clipboard.clone(),
            "mem" => {
                let images = self.browser.page().map_or(0, |p| p.decoded());
                out = format!("PSS {} KB, images {} KB", system::memory().unwrap_or(0), images >> 10);
            }
            "watch" => out = self.watch(rest.parse().map_err(|_| "watch SECONDS")?),
            "time" => {
                let (n, line) = rest.split_once(' ').ok_or("time N COMMAND")?;
                let mut times: Vec<f32> = Vec::new();
                for _ in 0..n.parse::<usize>().map_err(|_| "bad number")?.max(1) {
                    for step in line.split(" ; ") {
                        let t = Instant::now();
                        self.run(step)?;
                        times.push(t.elapsed().as_secs_f32() * 1000.0);
                    }
                }
                times.sort_by(f32::total_cmp);
                return Ok(format!("{line}: median {:.2} ms, worst {:.2} ms", times[times.len() / 2], times[times.len() - 1]));
            }
            "shot" => {
                self.draw();
                // The first look at a big picture only orders it.
                let start = Instant::now();
                while self.browser.page().is_some_and(Page::decoding) && start.elapsed() < Duration::from_secs(5) {
                    std::thread::sleep(Duration::from_millis(2));
                    self.browser.tick(Instant::now());
                    self.draw();
                }
                self.save(rest)?;
            }
            _ => return Err(HELP.into()),
        }
        self.draw();
        Ok(out)
    }

    fn key(&mut self, s: &str) -> Result<(), String> {
        let (mods, key) = menu::keys(s).ok_or_else(|| format!("unknown modifier in {s}"))?;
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
