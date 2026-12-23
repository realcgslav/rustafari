//! Okno, zdarzenia i nawigacja.

use crate::ui::{self, Bar, Look};
use rf_engine::{Frame, Glyphs, Loader, Page, Request};
use rf_net::Url;
use rf_text::Fonts;
use std::{
    num::NonZeroU32,
    rc::Rc,
    time::{Duration, Instant},
};
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, OwnedDisplayHandle},
    keyboard::{Key, ModifiersState, NamedKey},
    window::{CursorIcon, Window, WindowId},
};

type Surface = softbuffer::Surface<OwnedDisplayHandle, Rc<Window>>;

struct App {
    window: Option<(Rc<Window>, Surface)>,
    loader: Loader,
    fonts: Fonts,
    glyphs: Glyphs,
    frames: [Frame; 2],
    page: Option<Page>,
    /// Numer nawigacji i adres, na który czekamy.
    turn: u64,
    pending: Option<Url>,
    /// Strona, która prowadzi do następnej. Brak oznacza adres wpisany przez człowieka.
    from: Option<Url>,
    /// Zaplanowane przejście z `<meta http-equiv="refresh">`.
    refresh: Option<(Instant, Url)>,
    history: Vec<(Url, f32)>,
    at: usize,
    scroll: f32,
    bar: Bar,
    ui: Option<Page>,
    hot: Option<String>,
    mouse: (f32, f32),
    mods: ModifiersState,
}

pub fn run(start: Option<&str>) {
    let events = EventLoop::new().expect("brak systemu okien");
    let proxy = events.create_proxy();
    let mut app = App {
        window: None,
        loader: Loader::new(move || drop(proxy.send_event(()))),
        fonts: Fonts::system(),
        glyphs: Glyphs::default(),
        frames: [0; 2].map(|_| Frame { w: 0, h: 0, px: Vec::new() }),
        page: None,
        turn: 0,
        pending: None,
        from: None,
        refresh: None,
        history: Vec::new(),
        at: 0,
        scroll: 0.0,
        bar: Bar::default(),
        ui: None,
        hot: None,
        mouse: (0.0, 0.0),
        mods: ModifiersState::empty(),
    };
    match start.and_then(ui::address) {
        Some(u) => app.open(u),
        None => app.bar.focus(),
    }
    if let Err(e) = events.run_app(&mut app) {
        eprintln!("okno zakończyło się błędem: {e}");
    }
}

impl App {
    fn scale(&self) -> f32 {
        self.window.as_ref().map_or(1.0, |w| w.0.scale_factor() as f32)
    }

    /// Rozmiar strony w pikselach CSS.
    fn viewport(&self) -> (f32, f32) {
        let Some((w, _)) = &self.window else { return (1280.0, 800.0) };
        let (s, k) = (w.inner_size(), self.scale());
        (s.width as f32 / k, (s.height as f32 / k - ui::HEIGHT).max(1.0))
    }

    fn redraw(&self) {
        if let Some((w, _)) = &self.window {
            w.request_redraw();
        }
    }

    fn redraw_ui(&mut self) {
        self.ui = None;
        self.redraw();
    }

    // --- Nawigacja ---

    fn open(&mut self, url: Url) {
        if let Some(h) = self.history.get_mut(self.at) {
            h.1 = self.scroll;
        }
        self.history.truncate(self.at + 1);
        self.history.push((url, 0.0));
        self.at = self.history.len() - 1;
        self.load();
    }

    fn load(&mut self) {
        self.request(false);
    }

    fn request(&mut self, reload: bool) {
        let url = self.history[self.at].0.clone();
        self.turn += 1;
        self.refresh = None;
        self.bar = Bar { text: url.to_string(), ..Bar::default() };
        self.pending = Some(url.clone());
        self.loader.open(self.turn, Request { from: self.from.take(), reload, ..url.into() });
        self.redraw_ui();
    }

    fn go(&mut self, step: isize) {
        if let Some(to) = self.at.checked_add_signed(step).filter(|&t| t < self.history.len()) {
            self.history[self.at].1 = self.scroll;
            self.at = to;
            self.load();
        }
    }

    fn act(&mut self, id: &str) {
        match id {
            "back" => self.go(-1),
            "forward" => self.go(1),
            "reload" if !self.history.is_empty() => {
                self.history[self.at].1 = self.scroll;
                self.request(true);
            }
            "field" => {
                self.bar.focus();
                self.redraw_ui();
            }
            _ => {}
        }
    }

    fn receive(&mut self) {
        let mut changed = false;
        while let Ok(e) = self.loader.events.try_recv() {
            if e.page != self.turn {
                continue;
            }
            if let Some(url) = self.pending.take() {
                let mut page = Page::from_event(e, &url, &self.loader);
                match page.as_mut().and_then(|p| p.refresh.take()) {
                    // Strona pośrednia nie pojawia się na ekranie ani w historii.
                    Some((0.0, to)) => {
                        self.history[self.at] = (to, 0.0);
                        self.from = page.map(|p| p.url);
                        self.load();
                        continue;
                    }
                    later => self.refresh = later.map(|(s, to)| (Instant::now() + Duration::from_secs_f32(s.min(86400.0)), to)),
                }
                self.page = page;
                self.scroll = self.history[self.at].1;
                if let Some(p) = &self.page {
                    self.history[self.at].0 = p.url.clone();
                    if !self.bar.focused {
                        self.bar.text = p.url.to_string();
                    }
                    if let Some((w, _)) = &self.window {
                        w.set_title(if p.title.is_empty() { "Rustafari" } else { &p.title });
                    }
                }
                changed = true;
            } else if let Some(p) = &mut self.page {
                changed |= p.accept(e, &self.loader);
            }
        }
        if changed {
            self.redraw_ui();
        }
    }

    // --- Obraz ---

    fn draw(&mut self) {
        let (vw, vh) = self.viewport();
        let k = self.scale();
        let Some((window, surface)) = &mut self.window else { return };
        let size = window.inner_size();
        let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else { return };
        let (w_px, h_px) = (size.width as usize, size.height as usize);
        let top = ((ui::HEIGHT * k).round() as usize).min(h_px);
        let [bar, body] = &mut self.frames;
        (bar.w, bar.h, body.w, body.h) = (w_px, top, w_px, h_px - top);

        // Dopóki nowa strona nie ma stylów, zostaje poprzedni obraz.
        let ready = self.page.as_ref().is_some_and(Page::styled);
        if let Some(p) = self.page.as_mut().filter(|_| ready) {
            let first = p.height() == 0.0;
            p.update((vw, vh), &self.fonts, Some(&self.loader));
            if first && let Some(y) = p.url.fragment.as_deref().and_then(|f| p.anchor(f)) && self.scroll == 0.0 {
                self.scroll = y;
            }
            self.scroll = self.scroll.clamp(0.0, (p.height() - vh).max(0.0));
            p.paint(self.scroll, k, &self.fonts, &mut self.glyphs, body);
            scrollbar(body, self.scroll, vh, p.height(), k);
        } else if body.px.len() != body.w * body.h {
            body.px.clear();
            body.px.resize(body.w * body.h, 0xFFFF_FFFF);
        }

        let loading = self.pending.is_some() || self.page.as_ref().is_some_and(Page::loading);
        let look = Look { bar: &self.bar, back: self.at > 0, forward: self.at + 1 < self.history.len(), loading, hot: self.hot.as_deref(), width: vw };
        let fonts = &self.fonts;
        let ui = self.ui.get_or_insert_with(|| ui::page(&look, fonts));
        ui.update((vw, ui::HEIGHT), &self.fonts, None);
        ui.paint(0.0, k, &self.fonts, &mut self.glyphs, bar);

        if surface.resize(w, h).is_err() {
            return;
        }
        let Ok(mut buffer) = surface.buffer_mut() else { return };
        let (a, b) = buffer.split_at_mut(bar.px.len());
        a.copy_from_slice(&bar.px);
        b.copy_from_slice(&body.px);
        window.pre_present_notify();
        if let Err(e) = buffer.present() {
            eprintln!("nie udało się pokazać klatki: {e}");
        }
    }

    // --- Wejście ---

    fn scroll_by(&mut self, dy: f32) {
        let max = self.page.as_ref().map_or(0.0, |p| p.height() - self.viewport().1).max(0.0);
        let to = (self.scroll + dy).clamp(0.0, max);
        if to != self.scroll {
            self.scroll = to;
            self.redraw();
        }
    }

    fn hovered_link(&self) -> Option<Url> {
        let (x, y) = self.mouse;
        let p = self.page.as_ref().filter(|_| y >= ui::HEIGHT)?;
        p.link(p.hit(x, y - ui::HEIGHT + self.scroll)?)
    }

    fn moved(&mut self) {
        let (x, y) = self.mouse;
        let hot = self.ui.as_ref().filter(|_| y < ui::HEIGHT).and_then(|u| u.id_of(u.hit(x, y)?)).map(str::to_owned);
        let icon = match hot.as_deref() {
            Some("field") => CursorIcon::Text,
            _ if self.hovered_link().is_some() => CursorIcon::Pointer,
            _ => CursorIcon::Default,
        };
        if let Some((w, _)) = &self.window {
            w.set_cursor(icon);
        }
        if hot != self.hot {
            self.hot = hot;
            self.redraw_ui();
        }
    }

    fn click(&mut self) {
        if self.mouse.1 < ui::HEIGHT {
            if let Some(id) = self.hot.clone() {
                self.act(&id);
            }
            return;
        }
        if std::mem::take(&mut self.bar.focused) {
            self.redraw_ui();
        }
        let Some(url) = self.hovered_link() else { return };
        let same = self.page.as_ref().is_some_and(|p| Url { fragment: None, ..p.url.clone() } == Url { fragment: None, ..url.clone() });
        if let (true, Some(f)) = (same, &url.fragment) {
            if let Some(y) = self.page.as_ref().and_then(|p| p.anchor(f)) {
                self.scroll_by(y - self.scroll);
            }
        } else if url.is_http() || url.scheme == "file" && self.page.as_ref().is_some_and(|p| p.url.scheme == "file") {
            self.from = self.page.as_ref().map(|p| p.url.clone());
            self.open(url);
        }
    }

    fn key(&mut self, key: Key, text: Option<&str>) {
        let (ctrl, alt) = (self.mods.control_key(), self.mods.alt_key());
        let page = self.viewport().1 * 0.9;
        match key.as_ref() {
            Key::Character("l") if ctrl => self.act("field"),
            Key::Character("r") if ctrl => self.act("reload"),
            Key::Named(NamedKey::F5) => self.act("reload"),
            Key::Named(NamedKey::ArrowLeft) if alt => self.go(-1),
            Key::Named(NamedKey::ArrowRight) if alt => self.go(1),
            k if self.bar.focused => {
                let b = &mut self.bar;
                match k {
                    Key::Named(NamedKey::Enter) => {
                        if let Some(u) = ui::address(&b.text) {
                            self.open(u);
                        }
                    }
                    Key::Named(NamedKey::Escape) => {
                        b.focused = false;
                        if let Some(p) = &self.page {
                            b.text = p.url.to_string();
                        }
                    }
                    Key::Named(NamedKey::Backspace) => b.backspace(),
                    Key::Named(NamedKey::Delete) => b.delete(),
                    Key::Named(NamedKey::ArrowLeft) => b.left(),
                    Key::Named(NamedKey::ArrowRight) => b.right(),
                    Key::Named(NamedKey::Home) => (b.all, b.caret) = (false, 0),
                    Key::Named(NamedKey::End) => (b.all, b.caret) = (false, b.text.len()),
                    Key::Character("a") if ctrl => b.focus(),
                    _ if ctrl || alt => {}
                    _ => b.insert(text.unwrap_or_default()),
                }
                self.redraw_ui();
            }
            Key::Named(NamedKey::ArrowDown) => self.scroll_by(60.0),
            Key::Named(NamedKey::ArrowUp) => self.scroll_by(-60.0),
            Key::Named(NamedKey::Space) => self.scroll_by(if self.mods.shift_key() { -page } else { page }),
            Key::Named(NamedKey::PageDown) => self.scroll_by(page),
            Key::Named(NamedKey::PageUp) => self.scroll_by(-page),
            Key::Named(NamedKey::Home) => self.scroll_by(f32::MIN),
            Key::Named(NamedKey::End) => self.scroll_by(f32::MAX),
            _ => {}
        }
    }
}

/// Wąski uchwyt przewijania przy prawej krawędzi.
fn scrollbar(f: &mut Frame, scroll: f32, view: f32, height: f32, k: f32) {
    if height <= view + 1.0 {
        return;
    }
    let long = (view * view / height).max(32.0);
    let top = scroll / (height - view) * (view - long - 4.0) + 2.0;
    let px = |v: f32| (v * k).round() as usize;
    let (x0, x1) = (f.w.saturating_sub(px(8.0)), f.w.saturating_sub(px(3.0)));
    for y in px(top)..px(top + long).min(f.h) {
        for p in &mut f.px[y * f.w + x0..y * f.w + x1] {
            // Półprzezroczysta szarość czytelna na jasnym i ciemnym tle.
            *p = 0xFF00_0000 | ((*p & 0x00FE_FEFE) >> 1) + 0x0040_4040;
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes().with_title("Rustafari").with_inner_size(LogicalSize::new(1280.0, 860.0));
        let window = Rc::new(events.create_window(attrs).expect("nie udało się utworzyć okna"));
        let context = softbuffer::Context::new(events.owned_display_handle()).expect("brak dostępu do ekranu");
        let surface = Surface::new(&context, window.clone()).expect("brak bufora okna");
        self.window = Some((window, surface));
        self.redraw();
    }

    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        if let Some((_, url)) = self.refresh.take_if(|r| r.0 <= Instant::now()) {
            // Odświeżenie tej samej strony zachowuje miejsce, w którym czytamy.
            if self.history[self.at].0 == url { self.act("reload") } else { self.open(url) }
        }
        events.set_control_flow(self.refresh.as_ref().map_or(ControlFlow::Wait, |r| ControlFlow::WaitUntil(r.0)));
    }

    fn user_event(&mut self, _: &ActiveEventLoop, _: ()) {
        self.receive();
    }

    fn window_event(&mut self, events: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => events.exit(),
            WindowEvent::RedrawRequested => self.draw(),
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                if let Some(p) = &mut self.page {
                    p.invalidate();
                }
                self.redraw_ui();
            }
            WindowEvent::ModifiersChanged(m) => self.mods = m.state(),
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => self.key(event.logical_key, event.text.as_deref()),
            WindowEvent::CursorMoved { position, .. } => {
                let k = self.scale();
                self.mouse = (position.x as f32 / k, position.y as f32 / k);
                self.moved();
            }
            WindowEvent::MouseInput { state: ElementState::Pressed, button, .. } => match button {
                MouseButton::Left => self.click(),
                MouseButton::Back => self.go(-1),
                MouseButton::Forward => self.go(1),
                _ => {}
            },
            WindowEvent::MouseWheel { delta, .. } => self.scroll_by(match delta {
                MouseScrollDelta::LineDelta(_, y) => -y * 100.0,
                MouseScrollDelta::PixelDelta(p) => -p.y as f32 / self.scale(),
            }),
            _ => {}
        }
    }
}
