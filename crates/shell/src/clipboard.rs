//! The system clipboard: Wayland and X11. On other systems it works only inside the browser for now.

use winit::window::Window;

enum Kind {
    #[cfg(target_os = "linux")]
    Wayland(smithay_clipboard::Clipboard),
    #[cfg(target_os = "linux")]
    X11(Box<x11_clipboard::Clipboard>),
    Own(String),
}

pub struct Clipboard(Kind);

impl Clipboard {
    /// The window has to outlive the clipboard, because on Wayland they share a connection.
    pub fn new(window: &Window) -> Clipboard {
        #[cfg(target_os = "linux")]
        {
            use winit::raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
            if let Ok(RawDisplayHandle::Wayland(d)) = window.display_handle().map(|h| h.as_raw()) {
                // SAFETY: the pointer comes from a live window, and the fields of `App` drop the clipboard before it.
                return Clipboard(Kind::Wayland(unsafe { smithay_clipboard::Clipboard::new(d.display.as_ptr()) }));
            }
            if let Ok(c) = x11_clipboard::Clipboard::new() {
                return Clipboard(Kind::X11(Box::new(c)));
            }
        }
        let _ = window;
        Clipboard(Kind::Own(String::new()))
    }

    pub fn set(&mut self, text: String) {
        match &mut self.0 {
            #[cfg(target_os = "linux")]
            Kind::Wayland(c) => c.store(text),
            #[cfg(target_os = "linux")]
            Kind::X11(c) => {
                let a = &c.setter.atoms;
                if let Err(e) = c.store(a.clipboard, a.utf8_string, text) {
                    eprintln!("couldn't copy: {e}");
                }
            }
            Kind::Own(s) => *s = text,
        }
    }

    pub fn get(&mut self) -> String {
        match &mut self.0 {
            #[cfg(target_os = "linux")]
            Kind::Wayland(c) => c.load().unwrap_or_default(),
            #[cfg(target_os = "linux")]
            Kind::X11(c) => {
                let a = &c.getter.atoms;
                // The clipboard's owner may not answer, so the wait is short.
                let r = c.load(a.clipboard, a.utf8_string, a.property, std::time::Duration::from_millis(500));
                r.map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()
            }
            Kind::Own(s) => s.clone(),
        }
    }
}
