//! Rustafari: the browser window.

mod app;
mod browser;
mod clipboard;
mod drive;
mod haul;
mod login;
mod meanwhile;
mod menu;
mod pick;
mod plane;
mod popup;
mod settings;
mod shot;
mod store;
mod system;
#[cfg(test)]
mod film_tests;
#[cfg(test)]
mod guard_tests;
#[cfg(test)]
mod pdf_tests;
#[cfg(test)]
mod tests;
mod touchpad;
mod ui;
#[cfg(target_os = "linux")]
mod wayland;

fn main() {
    // The browser starts itself again to decode films. That process must stay as small as it can.
    rf_media::decoder::serve_if_asked();
    rf_pdf::serve_if_asked();
    system::limit_arenas();
    let _ = rf_css::sheet::CALM.set(system::calm);
    // A screenshot must not depend on the user's settings, so only the window asks the system.
    rf_css::sheet::DARK.store(std::env::var("RUSTAFARI_DARK").is_ok_and(|v| v != "0"), std::sync::atomic::Ordering::Relaxed);
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--shot") => shot::run(&args[1..]),
        Some("--drive") => drive::run(&args[1..]),
        // A misspelled option must not open a window or end up in the search engine.
        Some(a) if a.starts_with("--") => {
            eprintln!("unknown option {a}");
            std::process::exit(2);
        }
        start => app::run(start),
    }
}
