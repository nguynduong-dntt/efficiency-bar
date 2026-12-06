// Release builds run without a console window; debug builds keep it for logs.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod anim;
mod backdrop;
mod config;
mod placement;
mod render;
mod theme;
mod window;

fn main() {
    let config = config::load();
    if let Some(path) = config::path() {
        eprintln!("island: config at {}", path.display());
    }
    eprintln!(
        "island: click to expand/collapse, right-click to quit\n\
         island: Ctrl+Alt+I cycles idle/compact/expanded, Ctrl+Alt+P cycles positions,\n\
         island: Ctrl+Alt+T cycles themes"
    );

    if let Err(e) = window::run(config) {
        eprintln!("island: failed to start: {e}");
        std::process::exit(1);
    }
}
