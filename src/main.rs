// Release builds run without a console window; debug builds keep it for logs.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod alarms;
mod anim;
mod autostart;
mod clock;
mod backdrop;
mod config;
mod diag;
mod fullscreen;
mod island;
mod open;
mod placement;
mod render;
mod settings;
mod sources;
mod taskbar;
mod text;
mod theme;
mod tray;
mod ui;
mod watch;
mod window;

/// The name shown to people (tray, menus, Settings, Start with Windows).
pub const APP_NAME: &str = "Efficiency Bar";

fn main() {
    let config = config::load();
    if let Some(path) = config::path() {
        eprintln!("island: config at {}", path.display());
    }
    eprintln!(
        "island: click to expand (start a timer from there), right-click to quit\n\
         island: Ctrl+Alt+P cycles positions, Ctrl+Alt+T cycles themes, Ctrl+Alt+B docks in the taskbar"
    );

    if let Err(e) = window::run(config) {
        eprintln!("island: failed to start: {e}");
        std::process::exit(1);
    }
}
