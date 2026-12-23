//! Rustafari: okno przeglądarki.

mod app;
mod shot;
mod ui;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "--shot") {
        return shot::run(&args[1..]);
    }
    app::run(args.first().map(String::as_str));
}
