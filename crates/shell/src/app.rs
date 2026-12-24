//! The system window. Turns winit events into the browser's input and shows its picture.

use crate::{
    browser::{Browser, Want},
    clipboard::Clipboard,
    system::{self, Dirs},
    ui,
};
use rf_engine::{Cursor, Key, Loader, Mods};
use std::{
    num::NonZeroU32,
    panic::{AssertUnwindSafe, catch_unwind},
    rc::Rc,
    time::{Duration, Instant},
};
use winit::{
    application::ApplicationHandler,
    dpi::{LogicalPosition, LogicalSize},
    event::{ElementState, Ime, KeyEvent, MouseButton, MouseScrollDelta, TouchPhase, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, OwnedDisplayHandle},
    keyboard::{Key as WinitKey, NamedKey},
    window::{CursorIcon, Fullscreen, ResizeDirection, Window, WindowId},
};

type Surface = softbuffer::Surface<OwnedDisplayHandle, Rc<Window>>;

struct App {
    browser: Browser,
    // The order of fields matters: the clipboard uses the window's connection, so it goes first.
    clipboard: Option<Clipboard>,
    window: Option<(Surface, Rc<Window>)>,
    title: String,
    /// `None` when the page hides it.
    cursor: Option<CursorIcon>,
    /// The window edge under the mouse.
    edge: Option<ResizeDirection>,
}

/// How far from its edge the window can be resized, and the same along the edge near a corner.
const EDGE: f32 = 4.0;
const CORNER: f32 = 16.0;
/// The line around a window that doesn't fill the screen. It separates it from windows underneath.
const LINES: [u32; 2] = [0x00c9_c9c5, 0x0042_4240];

pub fn run(start: Option<&str>) {
    // Only a window with a person in front of it may make sounds. Screenshots and tests stay silent.
    rf_media::sound::allow();
    let events = EventLoop::new().expect("no window system");
    let proxy = events.create_proxy();
    let mut browser = Browser::new(Loader::new(move || {
        let _ = proxy.send_event(());
    }), Dirs::own());
    browser.recolor(system::dark());
    browser.buttons = system::window_buttons();
    if let Some(u) = start.and_then(|s| ui::address(s, browser.engine())) {
        browser.open(u.into());
    } else {
        browser.restore();
    }
    let mut app = App { browser, clipboard: None, window: None, title: String::new(), cursor: Some(CursorIcon::Default), edge: None };
    if let Err(e) = events.run_app(&mut app) {
        eprintln!("the window failed: {e}");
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
        if floats(window) {
            let line = LINES[usize::from(rf_css::sheet::dark())];
            buffer[..w].fill(line);
            buffer[w * (h - 1)..].fill(line);
            for row in buffer.chunks_exact_mut(w) {
                (row[0], row[w - 1]) = (line, line);
            }
        }
        window.pre_present_notify();
        // Only these places have to reach the screen.
        let side = |v: usize| NonZeroU32::new(v as u32);
        let fresh: Vec<_> = fresh.iter().filter_map(|&[x, y, w, h]| Some(softbuffer::Rect { x: x as u32, y: y as u32, width: side(w)?, height: side(h)? })).collect();
        if let Err(e) = buffer.present_with_damage(&fresh) {
            eprintln!("couldn't show a frame: {e}");
        }
        // The Wayland clipboard has to see the window's events before anyone copies text, but it can wait for the first frame.
        self.clipboard.get_or_insert_with(|| Clipboard::new(window));
    }

    /// Does part of the work so that a bug in the engine costs one page and not the whole browser.
    fn guard(&mut self, events: &ActiveEventLoop, f: impl FnOnce(&mut App)) {
        if catch_unwind(AssertUnwindSafe(|| f(self))).is_err() && !self.browser.crashed() {
            events.exit();
        }
    }

    fn resized(&mut self) {
        if let Some((_, w)) = &self.window {
            let (s, k) = (w.inner_size(), w.scale_factor() as f32);
            // The page hears about the full screen when its size is known already.
            let full = w.fullscreen().is_some();
            self.browser.resize((s.width as f32 / k, s.height as f32 / k), k);
            self.browser.fill(full);
        }
    }

    /// After every event: the clipboard, the title, the cursor and perhaps a new frame.
    fn follow(&mut self, events: &ActiveEventLoop) {
        for want in std::mem::take(&mut self.browser.wants) {
            let Some((_, window)) = &self.window else { continue };
            match want {
                Want::Copy(s) => self.clipboard.iter_mut().for_each(|c| c.set(s.clone())),
                Want::Paste => {
                    let text = self.clipboard.as_mut().map(Clipboard::get).unwrap_or_default();
                    self.browser.paste(&text);
                }
                Want::PasteAndGo => {
                    let text = self.clipboard.as_mut().map(Clipboard::get).unwrap_or_default();
                    self.browser.go_to(&text);
                }
                Want::Launch(path) => system::launch(path),
                Want::Reveal(path) => system::reveal(path),
                Want::Minimize => window.set_minimized(true),
                // A system that can't do one of these leaves the window as it is.
                Want::MoveWindow => _ = window.drag_window(),
                Want::Maximize => window.set_maximized(!window.is_maximized()),
                Want::Fullscreen => window.set_fullscreen(window.fullscreen().is_none().then_some(Fullscreen::Borderless(None))),
                Want::NewWindow => {
                    let made = std::env::current_exe().and_then(|exe| std::process::Command::new(exe).spawn());
                    if let Err(e) = made {
                        self.browser.say(format!("Couldn't open a window: {e}"));
                    }
                }
                Want::WindowMenu => window.show_window_menu(LogicalPosition::new(self.browser.mouse.0, self.browser.mouse.1)),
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
        let cursor = match self.edge {
            Some(e) => Some(e.into()),
            None => Some(self.browser.cursor()).filter(|c| *c != Cursor::None).map(icon),
        };
        if cursor != self.cursor {
            self.cursor = cursor;
            window.set_cursor_visible(cursor.is_some());
            window.set_cursor(cursor.unwrap_or_default());
        }
        if self.browser.needs_draw() {
            window.request_redraw();
        }
    }
}

/// Whether the window has free edges.
fn floats(w: &Window) -> bool {
    !w.is_maximized() && w.fullscreen().is_none()
}

/// The edge or corner of a window of size `(w, h)` under the point.
fn edge((x, y): (f32, f32), (w, h): (f32, f32)) -> Option<ResizeDirection> {
    if x.min(y).min(w - x).min(h - y) >= EDGE {
        return None;
    }
    use ResizeDirection::*;
    let side = |v: f32, size: f32| if v < CORNER { -1 } else if v > size - CORNER { 1 } else { 0 };
    Some(match (side(x, w), side(y, h)) {
        (-1, -1) => NorthWest,
        (1, -1) => NorthEast,
        (-1, 1) => SouthWest,
        (1, 1) => SouthEast,
        (-1, _) => West,
        (1, _) => East,
        (_, -1) => North,
        _ => South,
    })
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
            NamedKey::F3 => Key::Text("F3".into()),
            NamedKey::F5 => Key::Text("F5".into()),
            NamedKey::F6 => Key::Text("F6".into()),
            NamedKey::F11 => Key::Text("F11".into()),
            _ => return None,
        },
        // With a shortcut the letter on the key counts, not the control character it makes.
        WinitKey::Character(c) if mods.ctrl || mods.alt => Key::Text(c.to_lowercase()),
        _ => Key::Text(e.text?.to_string()),
    })
}

impl ApplicationHandler for App {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("Rustafari")
            .with_inner_size(LogicalSize::new(1280.0, 860.0))
            .with_min_inner_size(LogicalSize::new(360.0, 240.0))
            // The tabs and the address bar are the title bar.
            .with_decorations(false);
        #[cfg(target_os = "linux")]
        let attrs = {
            // The desktop finds the icon through this name: it matches `assets/rustafari.desktop`.
            use winit::platform::{wayland::WindowAttributesExtWayland as Wayland, x11::WindowAttributesExtX11 as X11};
            X11::with_name(Wayland::with_name(attrs, "rustafari", ""), "rustafari", "rustafari")
        };
        let window = Rc::new(events.create_window(attrs).expect("couldn't create a window"));
        window.set_ime_allowed(true);
        let context = softbuffer::Context::new(events.owned_display_handle()).expect("no access to the screen");
        let surface = Surface::new(&context, window.clone()).expect("no window buffer");
        window.request_redraw();
        self.window = Some((surface, window));
        self.resized();
    }

    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        let now = Instant::now();
        self.guard(events, |a| {
            a.browser.tick(now);
            a.follow(events);
        });
        // While scrolling, the screen sets the pace. The alarm is a spare, in case the system skips a frame.
        let frame = self.browser.needs_draw().then(|| now + Duration::from_millis(16));
        let next = frame.into_iter().chain(self.browser.wake_at()).min();
        events.set_control_flow(next.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }

    /// Something came from the network. Waking up is enough: `about_to_wait` takes care of it.
    fn user_event(&mut self, _: &ActiveEventLoop, _: ()) {}

    fn window_event(&mut self, events: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        self.guard(events, |a| a.handle(events, event));
    }
}

impl App {
    fn handle(&mut self, events: &ActiveEventLoop, event: WindowEvent) {
        let b = &mut self.browser;
        match event {
            WindowEvent::CloseRequested => {
                if b.may_quit() {
                    events.exit();
                }
            }
            WindowEvent::RedrawRequested => self.draw(),
            WindowEvent::Occluded(on) => b.covered = on,
            // The system's settings can only change while the user is somewhere else.
            WindowEvent::Focused(true) => b.recolor(system::dark()),
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => self.resized(),
            WindowEvent::ModifiersChanged(m) => {
                let m = m.state();
                b.mods = Mods { ctrl: m.control_key(), shift: m.shift_key(), alt: m.alt_key() };
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                if let Some(k) = key(event, b.mods) {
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
                let at = (position.x as f32 / k, position.y as f32 / k);
                self.edge = self.window.as_ref().filter(|w| floats(&w.1)).and_then(|w| edge(at, w.1.inner_size().to_logical::<f32>(k as f64).into()));
                b.moved(at);
            }
            WindowEvent::CursorLeft { .. } => {
                self.edge = None;
                b.left_window();
            }
            WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Left, .. } if self.edge.is_some() => {
                if let (Some(e), Some((_, w))) = (self.edge, &self.window) {
                    _ = w.drag_resize_window(e);
                }
            }
            WindowEvent::MouseInput { state, button, .. } => match (button, state) {
                (MouseButton::Left, ElementState::Pressed) => b.press(false),
                (MouseButton::Left, _) => b.release(false),
                (MouseButton::Middle, ElementState::Pressed) => b.press(true),
                (MouseButton::Middle, _) => b.release(true),
                (MouseButton::Right, ElementState::Pressed) => b.press_right(),
                (MouseButton::Back, ElementState::Pressed) => b.go(-1),
                (MouseButton::Forward, ElementState::Pressed) => b.go(1),
                _ => {}
            },
            WindowEvent::MouseWheel { delta, phase, .. } => match delta {
                MouseScrollDelta::LineDelta(x, y) => b.wheel(-x * 100.0, -y * 100.0, false),
                MouseScrollDelta::PixelDelta(p) => {
                    let k = self.window.as_ref().map_or(1.0, |w| w.1.scale_factor());
                    let now = Instant::now();
                    if (p.x, p.y) != (0.0, 0.0) {
                        b.slide(((-p.x / k) as f32, (-p.y / k) as f32), now);
                    }
                    if phase == TouchPhase::Ended {
                        b.lift(now);
                    }
                }
            },
            _ => {}
        }
    }
}
