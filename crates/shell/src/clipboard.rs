//! What goes between programs: the clipboard, the text marked with the mouse, and dragging. Each system has its own module or library;
//! where there is none, all of it works only inside the browser.

use rf_engine::{Freight, Load};
use std::{sync::mpsc::channel, time::Duration};
use winit::window::Window;

/// What the system tells about it.
pub enum Carried {
    /// What was asked for has come, later than the browser could wait.
    Late(Load),
    /// Something is over the window. `own` began in it, and anything else is still to be `Brought` with the same number.
    Enter { turn: u32, at: (f32, f32), own: bool },
    Brought { turn: u32, freight: Freight },
    Move((f32, f32)),
    /// Whether the reader asks for a copy with the keyboard.
    Ctrl(bool),
    Leave,
    Drop,
    /// What was carried out of the window has landed, with this effect.
    Done(u8),
}

enum Kind {
    #[cfg(target_os = "linux")]
    Wayland(crate::wayland::Desk),
    #[cfg(target_os = "linux")]
    X11(Box<x11_clipboard::Clipboard>),
    Own(Load),
}

pub struct Clipboard {
    kind: Kind,
    tell: std::sync::Arc<dyn Fn(Carried) + Send + Sync>,
}

/// How long the browser waits for another program. What comes later is pasted when it comes.
const WAIT: Duration = Duration::from_millis(150);

impl Clipboard {
    /// The window has to outlive the clipboard, because on Wayland they share a connection.
    pub fn new(window: &Window, tell: impl Fn(Carried) + Send + Sync + 'static) -> Clipboard {
        let tell = std::sync::Arc::new(tell);
        Clipboard { kind: Kind::new(window, tell.clone()), tell }
    }

    pub fn copy(&mut self, load: Load) {
        match &mut self.kind {
            #[cfg(target_os = "linux")]
            Kind::Wayland(d) => d.copy(load),
            #[cfg(target_os = "linux")]
            Kind::X11(c) => {
                let a = &c.setter.atoms;
                if let Err(e) = c.store(a.clipboard, a.utf8_string, load.text("text/plain").unwrap_or_default()) {
                    eprintln!("couldn't copy: {e}");
                }
            }
            Kind::Own(l) => *l = load,
        }
    }

    /// Text was selected, and the middle button may paste it.
    pub fn mark(&mut self, text: &str) {
        match &mut self.kind {
            #[cfg(target_os = "linux")]
            Kind::Wayland(d) => d.mark(text),
            #[cfg(target_os = "linux")]
            Kind::X11(c) => {
                let a = &c.setter.atoms;
                _ = c.store(a.primary, a.utf8_string, text);
            }
            // Other systems don't have this custom.
            Kind::Own(_) => {}
        }
    }

    /// What is on the clipboard, or what was marked. `None` when it takes longer; then it comes as `Carried::Late`.
    pub fn paste(&mut self, marked: bool) -> Option<Load> {
        match &mut self.kind {
            #[cfg(target_os = "linux")]
            Kind::Wayland(d) => {
                let (tx, rx) = channel();
                let tell = self.tell.clone();
                d.paste(marked, move |load| {
                    // Nobody listens there after the wait.
                    if let Err(e) = tx.send(load) {
                        tell(Carried::Late(e.0));
                    }
                });
                rx.recv_timeout(WAIT).ok()
            }
            #[cfg(target_os = "linux")]
            Kind::X11(c) => {
                let a = &c.getter.atoms;
                // The clipboard's owner may not answer, so the wait is short.
                let r = c.load(if marked { a.primary } else { a.clipboard }, a.utf8_string, a.property, Duration::from_millis(500));
                Some(r.map(|b| Load::plain(&String::from_utf8_lossy(&b))).unwrap_or_default())
            }
            Kind::Own(l) => Some(if marked { Load::default() } else { l.clone() }),
        }
    }

    /// Gives what the mouse carries to the system, if it takes such things. Otherwise the browser carries it itself.
    pub fn lift(&self, f: &Freight, icon: Option<(usize, usize, Vec<u32>)>, k: i32) {
        match &self.kind {
            #[cfg(target_os = "linux")]
            Kind::Wayland(d) => d.lift(f, icon, k),
            _ => _ = (f, icon, k),
        }
    }

    /// What would become of the thing over the window.
    pub fn answer(&self, turn: u32, effect: u8) {
        match &self.kind {
            #[cfg(target_os = "linux")]
            Kind::Wayland(d) => d.answer(turn, effect),
            _ => _ = (turn, effect),
        }
    }

    /// What became of the thing dropped on the window.
    pub fn taken(&self, turn: u32, effect: u8) {
        match &self.kind {
            #[cfg(target_os = "linux")]
            Kind::Wayland(d) => d.taken(turn, effect),
            _ => _ = (turn, effect),
        }
    }
}

impl Kind {
    fn new(window: &Window, tell: std::sync::Arc<dyn Fn(Carried) + Send + Sync>) -> Kind {
        #[cfg(target_os = "linux")]
        {
            use winit::raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
            if let Ok(RawDisplayHandle::Wayland(d)) = window.display_handle().map(|h| h.as_raw()) {
                // SAFETY: the pointer comes from a live window, and the fields of `Screen` drop the clipboard before it.
                return Kind::Wayland(unsafe { crate::wayland::Desk::new(d.display.as_ptr(), move |c| tell(c)) });
            }
            if let Ok(c) = x11_clipboard::Clipboard::new() {
                return Kind::X11(Box::new(c));
            }
        }
        _ = (window, tell);
        Kind::Own(Load::default())
    }
}
