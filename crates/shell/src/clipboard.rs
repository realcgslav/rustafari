//! Schowek systemowy: Wayland i X11. Na innych systemach działa na razie tylko wewnątrz przeglądarki.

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
    /// Okno musi żyć dłużej niż schowek, bo na Waylandzie dzielą połączenie.
    pub fn new(window: &Window) -> Clipboard {
        #[cfg(target_os = "linux")]
        {
            use winit::raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
            if let Ok(RawDisplayHandle::Wayland(d)) = window.display_handle().map(|h| h.as_raw()) {
                // SAFETY: wskaźnik pochodzi z działającego okna, a pola `App` zwalniają schowek przed nim.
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
                    eprintln!("nie udało się skopiować: {e}");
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
                // Właściciel schowka może nie odpowiadać, więc czekamy krótko.
                let r = c.load(a.clipboard, a.utf8_string, a.property, std::time::Duration::from_millis(500));
                r.map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()
            }
            Kind::Own(s) => s.clone(),
        }
    }
}
