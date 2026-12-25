//! Rustafari: the browser window.

mod app;
mod browser;
mod clipboard;
mod drive;
mod meanwhile;
mod menu;
mod pick;
mod popup;
mod settings;
mod shot;
mod store;
mod system;
#[cfg(test)]
mod tests;
mod touchpad;
mod ui;

fn main() {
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
