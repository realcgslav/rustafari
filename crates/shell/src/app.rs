//! The system window. Turns winit events into the browser's input and shows its picture.

use crate::{
    browser::{Browser, Want},
    clipboard::{Carried, Clipboard},
    meanwhile,
    plane::Plane,
    system::{self, Dirs},
    ui,
};
use rf_engine::{Cursor, Key, Load, Loader, Mods};
use std::{
    cell::RefCell,
    num::NonZeroU32,
    panic::{AssertUnwindSafe, catch_unwind},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    time::{Duration, Instant},
};
use winit::{
    application::ApplicationHandler,
    dpi::{LogicalPosition, LogicalSize},
    event::{ElementState, Ime, KeyEvent, MouseButton, MouseScrollDelta, TouchPhase, WindowEvent},
    event_loop::{ActiveEventLoop, EventLoop, EventLoopBuilder, OwnedDisplayHandle},
    keyboard::{Key as WinitKey, NamedKey},
    window::{CursorIcon, Fullscreen, ResizeDirection, Window, WindowId},
};

type Surface = softbuffer::Surface<OwnedDisplayHandle, Arc<Window>>;

/// What the thread of the window tells the browser.
enum Msg {
    Window(Arc<Window>, OwnedDisplayHandle),
    Event(WindowEvent),
    /// From the clipboard, or something dragged.
    Carried(Carried),
    /// Something came from the network.
    Wake,
}

/// The window as the browser has it. Input reaches it also in the middle of a page's script, see `meanwhile`.
struct Screen {
    events: Receiver<Msg>,
    /// For what comes from other threads than the window's.
    front: Front,
    /// The number of what is held over the window, and whether it was let go before its data came.
    over: (u32, bool),
    /// Came during a layout and has to wait for its end.
    next: Option<Msg>,
    // The order of fields matters: the clipboard uses the window's connection, so it goes first.
    clipboard: Option<Clipboard>,
    /// Asked for with the first film.
    plane: Option<Option<Plane>>,
    window: Option<(Surface, Arc<Window>)>,
    title: String,
    /// `None` when the page hides it.
    cursor: Option<CursorIcon>,
    /// The window edge under the mouse.
    edge: Option<ResizeDirection>,
    /// Whether a frame has been asked for and hasn't come yet. The other thread learns that a frame is on its way to the screen
    /// only when it is drawn, so a second request before that would bring a second frame at once.
    asked: bool,
    /// Whether the scripts and the layout of a frame are running.
    framing: bool,
}

/// The thread that talks to the system. It does nothing else, so it always has time for input.
#[derive(Clone)]
struct Front {
    browser: Sender<Msg>,
    waiting: Arc<AtomicBool>,
    window: bool,
}

/// How far from its edge the window can be resized, and the same along the edge near a corner.
const EDGE: f32 = 4.0;
const CORNER: f32 = 16.0;
/// The line around a window that doesn't fill the screen. It separates it from windows underneath.
const LINES: [u32; 2] = [0x00c9_c9c5, 0x0042_4240];

pub fn run(start: Option<&str>) {
    // Only a window with a person in front of it may make sounds. Screenshots and tests stay silent.
    rf_media::sound::allow();
    let (tx, events) = channel();
    let waiting = Arc::new(AtomicBool::new(false));
    let front = Front { browser: tx.clone(), waiting: waiting.clone(), window: false };
    let (ready, proxy) = channel();
    let mut own = front.clone();
    let system = std::thread::spawn(move || {
        let events = anywhere(EventLoop::builder()).build().expect("no window system");
        let _ = ready.send(events.create_proxy());
        if let Err(e) = events.run_app(&mut own) {
            eprintln!("the window failed: {e}");
        }
    });
    rf_engine::on_pause(meanwhile::pause);
    rf_engine::on_show(meanwhile::show);
    rf_engine::on_ask(meanwhile::ask);
    rf_engine::on_reader(meanwhile::reader);
    rf_engine::on_release(system::trim_memory);
    let mut browser = Browser::new(Loader::new(move || {
        let _ = tx.send(Msg::Wake);
    }), Dirs::own());
    browser.recolor(system::dark());
    browser.buttons = system::window_buttons();
    if let Some(u) = start.and_then(|s| ui::address(s, browser.engine())) {
        browser.open(u.into());
    } else {
        browser.restore();
    }
    let screen = Rc::new(RefCell::new(Screen { events, front, over: (0, false), next: None, clipboard: None, plane: None, window: None, title: String::new(), cursor: Some(CursorIcon::Default), edge: None, asked: false, framing: false }));
    let desk = screen.clone();
    browser.meanwhile.waiting = waiting;
    browser.meanwhile.desk = Some(Rc::new(move |b, sleep| {
        let first = if sleep { Screen::wait(&desk, b.needs_draw().then(|| Instant::now() + Duration::from_millis(16))) } else { None };
        first.into_iter().for_each(|m| Screen::take(&desk, b, m));
        Screen::serve(&desk, b);
    }));
    let mut next = None;
    while !browser.quit && !system.is_finished() {
        let first = Screen::wait(&screen, next);
        let turn = catch_unwind(AssertUnwindSafe(|| {
            first.into_iter().for_each(|m| Screen::take(&screen, &mut browser, m));
            Screen::serve(&screen, &mut browser);
            browser.tick(Instant::now());
            Screen::follow(&screen, &mut browser);
        }));
        // A bug in the engine costs one page and not the whole browser.
        if turn.is_err() && !browser.crashed() {
            break;
        }
        // While scrolling, the screen sets the pace. The alarm is a spare, in case the system skips a frame.
        let frame = browser.needs_draw().then(|| Instant::now() + Duration::from_millis(16));
        next = frame.into_iter().chain(browser.wake_at()).min();
    }
    // The window goes away at once, and only then the data is saved.
    browser.meanwhile.desk = None;
    drop(screen);
    if let Ok(p) = proxy.recv() {
        let _ = p.send_event(());
    }
    browser.finish();
    let _ = system.join();
}

/// The browser keeps the main thread, with its large stack and its memory, so the window gets another one.
fn anywhere(mut b: EventLoopBuilder<()>) -> EventLoopBuilder<()> {
    #[cfg(target_os = "linux")]
    {
        use winit::platform::{wayland::EventLoopBuilderExtWayland as Wayland, x11::EventLoopBuilderExtX11 as X11};
        Wayland::with_any_thread(&mut b, true);
        X11::with_any_thread(&mut b, true);
    }
    #[cfg(windows)]
    winit::platform::windows::EventLoopBuilderExtWindows::with_any_thread(&mut b, true);
    b
}

impl Screen {
    /// Sleeps until something happens, or until `next`.
    fn wait(me: &Rc<RefCell<Screen>>, next: Option<Instant>) -> Option<Msg> {
        let late = me.borrow_mut().next.take();
        if late.is_some() {
            return late;
        }
        let events = &me.borrow().events;
        match next {
            Some(t) => events.recv_timeout(t.saturating_duration_since(Instant::now())).ok(),
            None => events.recv().ok(),
        }
    }

    /// Handles everything that has come from the window. Never holds the window while the browser works, because that may
    /// lead back here.
    fn serve(me: &Rc<RefCell<Screen>>, b: &mut Browser) {
        b.meanwhile.waiting.store(false, Ordering::Relaxed);
        loop {
            let late = me.borrow_mut().next.take();
            let Some(m) = late.or_else(|| me.borrow().events.try_recv().ok()) else { break };
            if b.glancing() && !quick(&m, b) {
                // The order stays, so whatever came later waits too.
                me.borrow_mut().next = Some(m);
                b.meanwhile.waiting.store(true, Ordering::Relaxed);
                break;
            }
            Screen::take(me, b, m);
        }
        if b.glancing() {
            if b.needs_draw() {
                me.borrow_mut().ask(b);
            }
        } else if b.in_script() {
            Screen::follow(me, b);
        }
    }

    fn take(me: &Rc<RefCell<Screen>>, b: &mut Browser, m: Msg) {
        match m {
            Msg::Window(window, display) => {
                me.borrow_mut().open(b, window, display);
                Screen::resized(me, b);
            }
            Msg::Event(WindowEvent::RedrawRequested) => {
                me.borrow_mut().asked = false;
                let outer = std::mem::replace(&mut me.borrow_mut().framing, true);
                b.animate();
                me.borrow_mut().framing = outer;
                me.borrow_mut().draw(b);
            }
            Msg::Event(e) => Screen::handle(me, b, e),
            Msg::Carried(c) => Screen::carried(me, b, c),
            Msg::Wake => {}
        }
    }

    fn open(&mut self, b: &mut Browser, window: Arc<Window>, display: OwnedDisplayHandle) {
        let context = softbuffer::Context::new(display).expect("no access to the screen");
        let surface = Surface::new(&context, window.clone()).expect("no window buffer");
        self.window = Some((surface, window));
        self.ask(b);
    }

    fn draw(&mut self, b: &mut Browser) {
        let Some((surface, window)) = &mut self.window else { return };
        let (w, h) = b.pixels();
        let (Some(nw), Some(nh)) = (NonZeroU32::new(w as u32), NonZeroU32::new(h as u32)) else { return };
        if surface.resize(nw, nh).is_err() {
            return;
        }
        let Ok(mut buffer) = surface.buffer_mut() else { return };
        let age = buffer.age();
        let fresh = b.draw(&mut buffer, age).unwrap_or_else(|| vec![[0, 0, w, h]]);
        if floats(window) {
            let line = LINES[usize::from(rf_css::sheet::dark())];
            buffer[..w].fill(line);
            buffer[w * (h - 1)..].fill(line);
            for row in buffer.chunks_exact_mut(w) {
                (row[0], row[w - 1]) = (line, line);
            }
        }
        if b.has_film() || matches!(self.plane, Some(Some(_))) {
            let plane = self.plane.get_or_insert_with(|| Plane::new(window));
            // The line around the window stays visible.
            b.films = plane.as_ref().map(|_| usize::from(floats(window)));
            plane.iter_mut().for_each(|p| p.show(b.film(), window.scale_factor() as f32));
        }
        window.pre_present_notify();
        // Only these places have to reach the screen.
        let side = |v: usize| NonZeroU32::new(v as u32);
        let fresh: Vec<_> = fresh.iter().filter_map(|&[x, y, w, h]| Some(softbuffer::Rect { x: x as u32, y: y as u32, width: side(w)?, height: side(h)? })).collect();
        if let Err(e) = buffer.present_with_damage(&fresh) {
            eprintln!("couldn't show a frame: {e}");
        }
        // The Wayland clipboard has to see the window's events before anyone copies text, but it can wait for the first frame.
        self.clipboard.get_or_insert_with(|| {
            let front = self.front.clone();
            Clipboard::new(window, move |c| front.tell(Msg::Carried(c)))
        });
    }

    fn resized(me: &Rc<RefCell<Screen>>, b: &mut Browser) {
        let now = me.borrow().window.as_ref().map(|(_, w)| (w.inner_size(), w.scale_factor() as f32, w.fullscreen().is_some()));
        // The page's scripts run here, and they may need the window.
        if let Some((s, k, full)) = now {
            b.resize((s.width as f32 / k, s.height as f32 / k), k);
            // The page hears about the full screen when its size is known already.
            b.fill(full);
        }
    }

    /// After every event: the clipboard, the title, the cursor and perhaps a new frame.
    fn follow(me: &Rc<RefCell<Screen>>, b: &mut Browser) {
        let mut pasted: Vec<(bool, Load)> = Vec::new();
        for want in std::mem::take(&mut b.wants) {
            let me = &mut *me.borrow_mut();
            let Some((_, window)) = &me.window else { continue };
            match want {
                Want::Copy(l) => me.clipboard.iter_mut().for_each(|c| c.copy(l.clone())),
                Want::Mark(s) => me.clipboard.iter_mut().for_each(|c| c.mark(&s)),
                Want::Paste | Want::PasteMarked | Want::PasteAndGo => {
                    let load = me.clipboard.as_mut().and_then(|c| c.paste(want == Want::PasteMarked));
                    pasted.extend(load.map(|l| (want == Want::PasteAndGo, l)));
                }
                Want::Drag(f) => {
                    let k = window.scale_factor().ceil();
                    if let Some(c) = &me.clipboard {
                        c.lift(&f, b.haul_icon(k as f32), k as i32);
                    }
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
                        b.say(format!("Couldn't open a window: {e}"));
                    }
                }
                Want::WindowMenu => window.show_window_menu(LogicalPosition::new(b.mouse.0, b.mouse.1)),
            }
        }
        // Scripts may run now, so nobody holds the window.
        for (go, load) in pasted {
            if go { b.go_to(load.text("text/plain").unwrap_or_default()) } else { b.paste(load) }
        }
        let me = &mut *me.borrow_mut();
        let Some((_, window)) = &me.window else { return };
        me.plane.iter_mut().flatten().for_each(Plane::settle);
        let title = b.tab().title();
        if title != me.title {
            window.set_title(&title);
            me.title = title;
        }
        let cursor = match me.edge {
            Some(e) => Some(e.into()),
            None => Some(b.cursor()).filter(|c| *c != Cursor::None).map(icon),
        };
        if cursor != me.cursor {
            me.cursor = cursor;
            window.set_cursor_visible(cursor.is_some());
            window.set_cursor(cursor.unwrap_or_default());
        }
        if b.needs_draw() {
            me.ask(b);
        }
    }

    /// The clipboard, or something dragged by the system.
    fn carried(me: &Rc<RefCell<Screen>>, b: &mut Browser, c: Carried) {
        let turn = me.borrow().over.0;
        let answer = |e: u8| me.borrow().clipboard.iter().for_each(|c| c.answer(me.borrow().over.0, e));
        let fall = |b: &mut Browser| {
            let e = b.haul_drop();
            me.borrow().clipboard.iter().for_each(|c| c.taken(turn, e));
        };
        match c {
            Carried::Late(load) => b.paste(load),
            Carried::Enter { turn, at, own } => {
                me.borrow_mut().over = (turn, false);
                if own {
                    b.haul_shown();
                    answer(b.haul_to(at));
                } else {
                    b.mouse = at;
                }
            }
            Carried::Brought { turn, freight } => {
                // By now it may be gone, or something else may have come.
                if me.borrow().over.0 != turn {
                    return;
                }
                b.haul_in(freight);
                answer(b.haul_to(b.mouse));
                if me.borrow().over.1 {
                    fall(b);
                }
            }
            Carried::Move(at) if b.hauls() => answer(b.haul_to(at)),
            Carried::Move(at) => b.mouse = at,
            Carried::Ctrl(on) => {
                b.mods.ctrl = on;
                if b.hauls() {
                    answer(b.haul_to(b.mouse));
                }
            }
            Carried::Leave => {
                me.borrow_mut().over.0 = 0;
                b.mods.ctrl = false;
                b.haul_leave();
            }
            Carried::Drop if b.hauls() => fall(b),
            Carried::Drop => me.borrow_mut().over.1 = true,
            Carried::Done(e) => b.haul_end(e),
        }
    }

    /// Asks the system for a frame. While the scripts and the layout of a frame run, only the reader can ask for another one:
    /// what the page changes is in this one anyway.
    fn ask(&mut self, b: &Browser) {
        if self.framing && !b.owes_reader() {
            return;
        }
        if let Some((_, w)) = self.window.as_ref().filter(|_| !std::mem::replace(&mut self.asked, true)) {
            w.request_redraw();
        }
    }
}

/// Whether the window can be served even while the page is being laid out.
fn quick(m: &Msg, b: &mut Browser) -> bool {
    match m {
        Msg::Wake | Msg::Event(WindowEvent::RedrawRequested) => true,
        Msg::Event(WindowEvent::MouseWheel { .. }) => b.can_glance(),
        Msg::Event(WindowEvent::CursorMoved { .. }) => !b.is_dragging(),
        Msg::Event(WindowEvent::KeyboardInput { event, .. }) => key(event.clone(), b.mods).is_none_or(|k| b.can_glance_key(&k)),
        _ => false,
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
            NamedKey::ContextMenu => Key::Menu,
            NamedKey::F10 => Key::Text("F10".into()),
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

impl ApplicationHandler for Front {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        if std::mem::replace(&mut self.window, true) {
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
        let window = Arc::new(events.create_window(attrs).expect("couldn't create a window"));
        window.set_ime_allowed(true);
        self.tell(Msg::Window(window, events.owned_display_handle()));
    }

    /// The browser has ended.
    fn user_event(&mut self, events: &ActiveEventLoop, _: ()) {
        events.exit();
    }

    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        self.tell(Msg::Event(event));
    }
}

impl Front {
    fn tell(&self, m: Msg) {
        let _ = self.browser.send(m);
        self.waiting.store(true, Ordering::Relaxed);
    }
}

impl Screen {
    fn handle(me: &Rc<RefCell<Screen>>, b: &mut Browser, event: WindowEvent) {
        let scale = || me.borrow().window.as_ref().map_or(1.0, |w| w.1.scale_factor());
        match event {
            WindowEvent::CloseRequested => {
                if b.may_quit() {
                    b.quit = true;
                }
            }
            WindowEvent::Occluded(on) => b.cover(on),
            // The system's settings can only change while the user is somewhere else.
            WindowEvent::Focused(true) => b.recolor(system::dark()),
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => Screen::resized(me, b),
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
            WindowEvent::Ime(Ime::Commit(text)) => b.insert(&text),
            // X11 and Windows. They tell of one file at a time, and let all of them go with the first `DroppedFile`.
            WindowEvent::HoveredFile(path) => b.haul_file(&path),
            WindowEvent::HoveredFileCancelled => b.haul_leave(),
            WindowEvent::DroppedFile(_) => _ = b.haul_drop(),
            WindowEvent::CursorMoved { position, .. } => {
                let k = scale() as f32;
                let at = (position.x as f32 / k, position.y as f32 / k);
                let mut s = me.borrow_mut();
                s.edge = s.window.as_ref().filter(|w| floats(&w.1)).and_then(|w| edge(at, w.1.inner_size().to_logical::<f32>(k as f64).into()));
                drop(s);
                b.moved(at);
            }
            WindowEvent::CursorLeft { .. } => {
                me.borrow_mut().edge = None;
                b.left_window();
            }
            WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Left, .. } if me.borrow().edge.is_some() => {
                let s = me.borrow();
                if let (Some(e), Some((_, w))) = (s.edge, &s.window) {
                    _ = w.drag_resize_window(e);
                }
            }
            WindowEvent::MouseInput { state, button, .. } => match (button, state) {
                (MouseButton::Left, ElementState::Pressed) => b.press(false),
                (MouseButton::Left, _) => b.release(false),
                (MouseButton::Middle, ElementState::Pressed) => b.press(true),
                (MouseButton::Middle, _) => b.release(true),
                (MouseButton::Right, ElementState::Pressed) => b.press_right(),
                (MouseButton::Right, _) => b.release_right(),
                (MouseButton::Back, ElementState::Pressed) => b.go(-1),
                (MouseButton::Forward, ElementState::Pressed) => b.go(1),
                _ => {}
            },
            WindowEvent::MouseWheel { delta, phase, .. } => match delta {
                MouseScrollDelta::LineDelta(x, y) => b.wheel(-x * 100.0, -y * 100.0, false),
                MouseScrollDelta::PixelDelta(p) => {
                    let k = scale();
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
