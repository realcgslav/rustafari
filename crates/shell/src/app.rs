//! Okno systemowe. Tłumaczy zdarzenia winit na wejście przeglądarki i pokazuje jej obraz.

use crate::{
    browser::{Browser, Want},
    clipboard::Clipboard,
    system::Dirs,
    ui,
};
use rf_engine::{Cursor, Key, Loader, Mods};
use std::{
    num::NonZeroU32,
    rc::Rc,
    time::{Duration, Instant},
};
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::{ElementState, Ime, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, OwnedDisplayHandle},
    keyboard::{Key as WinitKey, NamedKey},
    window::{CursorIcon, Window, WindowId},
};

type Surface = softbuffer::Surface<OwnedDisplayHandle, Rc<Window>>;

struct App {
    browser: Browser,
    // Kolejność pól jest ważna: schowek korzysta z połączenia okna, więc znika pierwszy.
    clipboard: Option<Clipboard>,
    window: Option<(Surface, Rc<Window>)>,
    title: String,
    cursor: Cursor,
}

pub fn run(start: Option<&str>) {
    let events = EventLoop::new().expect("brak systemu okien");
    let proxy = events.create_proxy();
    let mut browser = Browser::new(Loader::new(move || {
        let _ = proxy.send_event(());
    }), Dirs::own());
    if let Some(u) = start.and_then(ui::address) {
        browser.open(u.into());
    }
    let mut app = App { browser, clipboard: None, window: None, title: String::new(), cursor: Cursor::Default };
    if let Err(e) = events.run_app(&mut app) {
        eprintln!("okno zakończyło się błędem: {e}");
    }
    app.browser.finish();
}

impl App {
    fn draw(&mut self) {
        let Some((surface, window)) = &mut self.window else { return };
        let (w, h) = self.browser.pixels();
        let (Some(nw), Some(nh)) = (NonZeroU32::new(w as u32), NonZeroU32::new(h as u32)) else { return };
        if surface.resize(nw, nh).is_err() {
            return;
        }
        let Ok(mut buffer) = surface.buffer_mut() else { return };
        let age = buffer.age();
        let fresh = self.browser.draw(&mut buffer, age).unwrap_or_else(|| vec![[0, 0, w, h]]);
        window.pre_present_notify();
        // Tylko te miejsca system okien musi przenieść na ekran.
        let side = |v: usize| NonZeroU32::new(v as u32);
        let fresh: Vec<_> = fresh.iter().filter_map(|&[x, y, w, h]| Some(softbuffer::Rect { x: x as u32, y: y as u32, width: side(w)?, height: side(h)? })).collect();
        if let Err(e) = buffer.present_with_damage(&fresh) {
            eprintln!("nie udało się pokazać klatki: {e}");
        }
        // Schowek Waylanda musi widzieć zdarzenia okna, zanim ktoś skopiuje tekst, ale może poczekać na pierwszą klatkę.
        self.clipboard.get_or_insert_with(|| Clipboard::new(window));
    }

    fn resized(&mut self) {
        if let Some((_, w)) = &self.window {
            let (s, k) = (w.inner_size(), w.scale_factor() as f32);
            self.browser.resize((s.width as f32 / k, s.height as f32 / k), k);
        }
    }

    /// Po każdym zdarzeniu: schowek, tytuł, kursor i ewentualna nowa klatka.
    fn follow(&mut self, events: &ActiveEventLoop) {
        for want in std::mem::take(&mut self.browser.wants) {
            let Some(c) = &mut self.clipboard else { continue };
            match want {
                Want::Copy(s) => c.set(s),
                Want::Paste => {
                    let text = c.get();
                    self.browser.paste(&text);
                }
            }
        }
        if self.browser.quit {
            return events.exit();
        }
        let Some((_, window)) = &self.window else { return };
        let title = self.browser.tab().title();
        if title != self.title {
            window.set_title(&title);
            self.title = title;
        }
        let cursor = self.browser.cursor();
        if cursor != self.cursor {
            self.cursor = cursor;
            window.set_cursor_visible(cursor != Cursor::None);
            window.set_cursor(icon(cursor));
        }
        if self.browser.needs_draw() {
            window.request_redraw();
        }
    }
}

fn icon(c: Cursor) -> CursorIcon {
    match c {
        Cursor::Auto | Cursor::Default | Cursor::None => CursorIcon::Default,
        Cursor::Pointer => CursorIcon::Pointer,
        Cursor::Text => CursorIcon::Text,
        Cursor::Wait => CursorIcon::Wait,
        Cursor::Help => CursorIcon::Help,
        Cursor::Move => CursorIcon::Move,
        Cursor::NotAllowed => CursorIcon::NotAllowed,
        Cursor::Grab => CursorIcon::Grab,
        Cursor::Grabbing => CursorIcon::Grabbing,
        Cursor::Crosshair => CursorIcon::Crosshair,
        Cursor::ColResize => CursorIcon::ColResize,
        Cursor::RowResize => CursorIcon::RowResize,
        Cursor::EwResize => CursorIcon::EwResize,
        Cursor::NsResize => CursorIcon::NsResize,
        Cursor::ZoomIn => CursorIcon::ZoomIn,
        Cursor::ZoomOut => CursorIcon::ZoomOut,
        Cursor::Progress => CursorIcon::Progress,
    }
}

fn key(e: KeyEvent, mods: Mods) -> Option<Key> {
    Some(match e.logical_key {
        WinitKey::Named(n) => match n {
            NamedKey::Enter => Key::Enter,
            NamedKey::Tab => Key::Tab,
            NamedKey::Escape => Key::Escape,
            NamedKey::Backspace => Key::Backspace,
            NamedKey::Delete => Key::Delete,
            NamedKey::ArrowLeft => Key::Left,
            NamedKey::ArrowRight => Key::Right,
            NamedKey::ArrowUp => Key::Up,
            NamedKey::ArrowDown => Key::Down,
            NamedKey::Home => Key::Home,
            NamedKey::End => Key::End,
            NamedKey::PageUp => Key::PageUp,
            NamedKey::PageDown => Key::PageDown,
            NamedKey::Space => Key::Text(" ".into()),
            _ => return None,
        },
        // Ze skrótem liczy się litera klawisza, a nie znak sterujący, który z niego powstaje.
        WinitKey::Character(c) if mods.ctrl || mods.alt => Key::Text(c.to_lowercase()),
        _ => Key::Text(e.text?.to_string()),
    })
}

impl ApplicationHandler for App {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes().with_title("Rustafari").with_inner_size(LogicalSize::new(1280.0, 860.0));
        let window = Rc::new(events.create_window(attrs).expect("nie udało się utworzyć okna"));
        window.set_ime_allowed(true);
        let context = softbuffer::Context::new(events.owned_display_handle()).expect("brak dostępu do ekranu");
        let surface = Surface::new(&context, window.clone()).expect("brak bufora okna");
        window.request_redraw();
        self.window = Some((surface, window));
        self.resized();
    }

    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        let now = Instant::now();
        self.browser.tick(now);
        self.follow(events);
        // Podczas przewijania klatki wyznacza ekran. Budzik jest zapasem, gdyby system pominął którąś.
        let next = if self.browser.needs_draw() { Some(now + Duration::from_millis(16)) } else { self.browser.wake_at() };
        events.set_control_flow(next.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }

    fn user_event(&mut self, _: &ActiveEventLoop, _: ()) {
        self.browser.receive();
    }

    fn window_event(&mut self, events: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let b = &mut self.browser;
        match event {
            WindowEvent::CloseRequested => {
                if b.may_quit() {
                    events.exit();
                }
            }
            WindowEvent::RedrawRequested => self.draw(),
            WindowEvent::Occluded(on) => b.covered = on,
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => self.resized(),
            WindowEvent::ModifiersChanged(m) => {
                let m = m.state();
                b.mods = Mods { ctrl: m.control_key(), shift: m.shift_key(), alt: m.alt_key() };
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                if event.logical_key == WinitKey::Named(NamedKey::F5) {
                    b.reload();
                } else if let Some(k) = key(event, b.mods) {
                    b.key(k);
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if let Some(k) = key(event, b.mods) {
                    b.key_up(&k);
                }
            }
            WindowEvent::Ime(Ime::Commit(text)) => b.paste(&text),
            WindowEvent::CursorMoved { position, .. } => {
                let k = self.window.as_ref().map_or(1.0, |w| w.1.scale_factor() as f32);
                b.moved((position.x as f32 / k, position.y as f32 / k));
            }
            WindowEvent::CursorLeft { .. } => b.left_window(),
            WindowEvent::MouseInput { state, button, .. } => match (button, state) {
                (MouseButton::Left, ElementState::Pressed) => b.press(false),
                (MouseButton::Left, _) => b.release(false),
                (MouseButton::Middle, ElementState::Pressed) => b.press(true),
                (MouseButton::Middle, _) => b.release(true),
                (MouseButton::Back, ElementState::Pressed) => b.go(-1),
                (MouseButton::Forward, ElementState::Pressed) => b.go(1),
                _ => {}
            },
            WindowEvent::MouseWheel { delta, .. } => match delta {
                MouseScrollDelta::LineDelta(x, y) => b.wheel(-x * 100.0, -y * 100.0, false),
                MouseScrollDelta::PixelDelta(p) => {
                    let k = self.window.as_ref().map_or(1.0, |w| w.1.scale_factor());
                    b.wheel((-p.x / k) as f32, (-p.y / k) as f32, true);
                }
            },
            _ => {}
        }
    }
}
