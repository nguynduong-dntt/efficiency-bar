//! User configuration, stored at `%APPDATA%\island\config.toml`.
//!
//! The file is watched and re-applied whenever it's saved. Changes made from
//! the tray menu or hotkeys are written back by editing just that one line,
//! so your comments and layout are kept.

use crate::placement::Anchor;
use crate::taskbar::Slot;
use crate::theme::{Mode, ThemeKind};
use crate::theme::color::Rgba;
use serde::Deserialize;
use std::path::PathBuf;

/// Written to disk the first time Island runs.
const DEFAULT_TOML: &str = r##"# Island configuration. Sizes are in logical pixels (scaled with display DPI).
# Changes apply as soon as you save this file.

# top-center | top-left | top-right | bottom-center | bottom-left | bottom-right
anchor = "top-center"

# Distance from the screen edge.
margin = 10

# Size of the idle island.
width = 200
height = 36

# Corner radius, 4..16 (Windows 11 apps use 8).
corner_radius = 8

# Subtle 1px hairline border, like Windows 11 flyouts.
border = true

# opaque   - solid dark/light surface
# blur     - acrylic: blurs whatever is behind the island
# clear    - no fill, just an outline
# accent   - the color below
# adaptive - tinted from your wallpaper, with contrasting text
theme = "opaque"

# Light or dark surfaces: system (follow Windows) | light | dark
mode = "system"

# Blur theme: 0 = clear glass … 100 = solid.
blur_opacity = 0

# Fill for the "accent" theme: #RRGGBB, or #RRGGBBAA for transparency.
color = "#2B5797"

# Dock the island inside the taskbar instead of at `anchor`
# (toggle any time with Ctrl+Alt+B). It expands upward out of the taskbar.
taskbar = false

# Where in the taskbar: auto | left | center | right
# (auto = next to the tray, or centered if your taskbar icons are left-aligned)
taskbar_slot = "auto"

# Show the date and time on the resting island.
show_clock = true

# Alarms (up to 3), set from the island's Alarm tab or here:
# "HH:MM once|daily on|off", e.g. alarms = ["07:30 daily on"]
alarms = []

# Which monitor: primary | active (the monitor of the window you're using)
monitor = "primary"

# Get out of the way while a full-screen app (game, video, F11) is in front.
hide_in_fullscreen = true

# Full-screen apps that the island stays visible over (program names).
# Snipping Tool's capture screen is full-screen; keeping the island visible
# means it shows up in your screenshots.
fullscreen_exceptions = ["SnippingTool", "ScreenClippingHost"]
"##;

/// Which monitor the island lives on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MonitorChoice {
    #[default]
    Primary,
    /// Follow the monitor of the foreground window.
    Active,
}

impl MonitorChoice {
    pub fn as_str(self) -> &'static str {
        match self {
            MonitorChoice::Primary => "primary",
            MonitorChoice::Active => "active",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct Config {
    pub anchor: Anchor,
    pub margin: f32,
    pub width: f32,
    pub height: f32,
    pub corner_radius: f32,
    pub border: bool,
    pub theme: ThemeKind,
    pub mode: Mode,
    pub blur_opacity: u8,
    pub color: Rgba,
    pub taskbar: bool,
    pub taskbar_slot: Slot,
    pub monitor: MonitorChoice,
    pub hide_in_fullscreen: bool,
    pub fullscreen_exceptions: Vec<String>,
    pub show_clock: bool,
    pub alarms: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            anchor: Anchor::TopCenter,
            margin: 10.0,
            width: 200.0,
            height: 36.0,
            corner_radius: 8.0,
            border: true,
            theme: ThemeKind::Opaque,
            mode: Mode::System,
            blur_opacity: 0,
            color: Rgba::rgb(0x2B, 0x57, 0x97),
            taskbar: false,
            taskbar_slot: Slot::Auto,
            monitor: MonitorChoice::Primary,
            hide_in_fullscreen: true,
            fullscreen_exceptions: vec!["SnippingTool".into(), "ScreenClippingHost".into()],
            show_clock: true,
            alarms: Vec::new(),
        }
    }
}

impl Config {
    /// Clamp values into sane ranges so a typo can't make the island vanish.
    fn sanitized(mut self) -> Self {
        self.width = self.width.clamp(40.0, 800.0);
        self.height = self.height.clamp(20.0, 400.0);
        self.margin = self.margin.clamp(0.0, 200.0);
        self.corner_radius = self.corner_radius.clamp(4.0, 16.0);
        self.blur_opacity = self.blur_opacity.min(100);
        self
    }
}

/// Every setting that differs between `old` and `new`, as (key, TOML value).
/// Alarms are saved by the island itself, so they're left out.
pub fn changes(old: &Config, new: &Config) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    let list = |v: &[String]| format!("[{}]", v.iter().map(|s| quoted(s)).collect::<Vec<_>>().join(", "));
    macro_rules! diff {
        ($field:ident, $fmt:expr) => {
            if old.$field != new.$field {
                out.push((stringify!($field), $fmt(&new.$field)));
            }
        };
    }
    diff!(anchor, |a: &Anchor| quoted(a.as_str()));
    diff!(margin, |v: &f32| v.to_string());
    diff!(width, |v: &f32| v.to_string());
    diff!(height, |v: &f32| v.to_string());
    diff!(corner_radius, |v: &f32| v.to_string());
    diff!(border, |v: &bool| v.to_string());
    diff!(theme, |t: &ThemeKind| quoted(t.as_str()));
    diff!(mode, |m: &Mode| quoted(m.as_str()));
    diff!(blur_opacity, |v: &u8| v.to_string());
    diff!(color, |c: &Rgba| quoted(&c.to_hex()));
    diff!(taskbar, |v: &bool| v.to_string());
    diff!(taskbar_slot, |s: &Slot| quoted(s.as_str()));
    diff!(monitor, |m: &MonitorChoice| quoted(m.as_str()));
    diff!(hide_in_fullscreen, |v: &bool| v.to_string());
    diff!(fullscreen_exceptions, |v: &Vec<String>| list(v));
    diff!(show_clock, |v: &bool| v.to_string());
    out
}

/// Save every setting that changed from `old` to `new`.
pub fn save_changes(old: &Config, new: &Config) {
    for (key, value) in changes(old, new) {
        save(key, &value);
    }
}

pub fn path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|dir| PathBuf::from(dir).join("island").join("config.toml"))
}

/// Load the config at startup, creating the default file if none exists.
/// Parse errors are reported and fall back to defaults.
pub fn load() -> Config {
    let Some(path) = path() else {
        return Config::default();
    };
    if !path.exists() {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = std::fs::write(&path, DEFAULT_TOML) {
            crate::diag::log(&format!("could not write {}: {e}", path.display()));
        }
        return Config::default();
    }
    reload().unwrap_or_else(|e| {
        crate::diag::log(&format!("{e}; using defaults"));
        Config::default()
    })
}

/// Re-read the file after it changed. On a mistake, the error says what's
/// wrong and the caller keeps the current settings.
pub fn reload() -> Result<Config, String> {
    let path = path().ok_or("no %APPDATA%")?;
    let text = std::fs::read_to_string(&path).map_err(|e| format!("could not read {}: {e}", path.display()))?;
    parse(&text).map_err(|e| format!("error in {}: {e}", path.display()))
}

fn parse(text: &str) -> Result<Config, toml::de::Error> {
    toml::from_str::<Config>(text).map(Config::sanitized)
}

/// Save one setting (`value` is already TOML, e.g. `"\"blur\""` or `"true"`),
/// keeping the rest of the file, comments included, as it is.
pub fn save(key: &str, value: &str) {
    let Some(path) = path() else { return };
    let text = std::fs::read_to_string(&path).unwrap_or_else(|_| DEFAULT_TOML.to_string());
    match std::fs::write(&path, set_value(&text, key, value)) {
        Ok(()) => crate::diag::log(&format!("saved {key} = {value}")),
        Err(e) => crate::diag::log(&format!("could not save {key} to {}: {e}", path.display())),
    }
}

/// Replace the `key = …` line (or append one if missing).
fn set_value(text: &str, key: &str, value: &str) -> String {
    let mut done = false;
    let mut lines: Vec<String> = text
        .lines()
        .map(|line| {
            let t = line.trim_start();
            let is_key = !t.starts_with('#') && t.strip_prefix(key).is_some_and(|rest| rest.trim_start().starts_with('='));
            if is_key && !done {
                done = true;
                format!("{key} = {value}")
            } else {
                line.to_string()
            }
        })
        .collect();
    if !done {
        lines.push(format!("{key} = {value}"));
    }
    lines.join("\n") + "\n"
}

/// A TOML string literal.
pub fn quoted(s: &str) -> String {
    format!("\"{s}\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_file_matches_default_struct() {
        assert_eq!(parse(DEFAULT_TOML).unwrap(), Config::default());
    }

    #[test]
    fn partial_file_fills_defaults() {
        let cfg = parse(r#"anchor = "bottom-right""#).unwrap();
        assert_eq!(cfg.anchor, Anchor::BottomRight);
        assert_eq!(cfg.width, 200.0);
        assert!(cfg.hide_in_fullscreen);
    }

    #[test]
    fn out_of_range_values_are_clamped() {
        let cfg = parse("corner_radius = 99\nwidth = 1").unwrap();
        assert_eq!(cfg.corner_radius, 16.0);
        assert_eq!(cfg.width, 40.0);
    }

    #[test]
    fn theme_and_color() {
        let cfg = parse("theme = \"solid\"\ncolor = \"#FF8800\"").unwrap();
        assert_eq!(cfg.theme, ThemeKind::Accent);
        assert_eq!(cfg.color, Rgba::rgb(0xFF, 0x88, 0x00));
        assert!(parse(r#"color = "orange""#).is_err());
        assert!(parse(r#"theme = "glass""#).is_err());
    }

    #[test]
    fn taskbar_and_monitor_options() {
        let cfg = parse("taskbar = true\ntaskbar_slot = \"center\"\nmonitor = \"active\"").unwrap();
        assert!(cfg.taskbar);
        assert_eq!(cfg.taskbar_slot, Slot::Center);
        assert_eq!(cfg.monitor, MonitorChoice::Active);
        assert!(parse(r#"taskbar_slot = "middle""#).is_err());
        assert!(parse(r#"monitor = "left""#).is_err());
    }

    #[test]
    fn bad_anchor_is_an_error() {
        assert!(parse(r#"anchor = "middle""#).is_err());
    }

    #[test]
    fn saving_edits_only_that_line() {
        let text = "# my note\ntheme = \"opaque\"\ntaskbar_slot = \"auto\"\ntaskbar = false\n";
        let out = set_value(text, "taskbar", "true");
        assert_eq!(out, "# my note\ntheme = \"opaque\"\ntaskbar_slot = \"auto\"\ntaskbar = true\n");
        let out = set_value(&out, "theme", &quoted("blur"));
        assert!(out.contains("theme = \"blur\"") && out.contains("# my note"));
    }

    #[test]
    fn saving_a_missing_key_appends_it_and_ignores_comments() {
        let out = set_value("# theme = \"solid\"\n", "theme", &quoted("clear"));
        assert_eq!(out, "# theme = \"solid\"\ntheme = \"clear\"\n");
        assert_eq!(parse(&out).unwrap().theme, ThemeKind::Clear);
    }

    #[test]
    fn every_changed_setting_saves_and_reloads() {
        let old = Config::default();
        let new = Config {
            anchor: Anchor::BottomRight,
            corner_radius: 12.0,
            border: false,
            theme: ThemeKind::Accent,
            mode: Mode::Dark,
            blur_opacity: 75,
            color: Rgba::rgb(0xFF, 0x88, 0x00).with_alpha(0xCC),
            taskbar: true,
            taskbar_slot: Slot::Center,
            monitor: MonitorChoice::Active,
            hide_in_fullscreen: false,
            fullscreen_exceptions: vec!["vlc".into()],
            show_clock: false,
            ..old.clone()
        };
        let mut text = DEFAULT_TOML.to_string();
        for (key, value) in changes(&old, &new) {
            text = set_value(&text, key, &value);
        }
        assert_eq!(parse(&text).unwrap(), new);
        assert!(changes(&new, &new).is_empty());
    }

    #[test]
    fn saved_defaults_round_trip() {
        let mut text = DEFAULT_TOML.to_string();
        text = set_value(&text, "anchor", &quoted(Anchor::BottomLeft.as_str()));
        text = set_value(&text, "theme", &quoted(ThemeKind::Adaptive.as_str()));
        text = set_value(&text, "monitor", &quoted(MonitorChoice::Active.as_str()));
        let cfg = parse(&text).unwrap();
        assert_eq!((cfg.anchor, cfg.theme, cfg.monitor), (Anchor::BottomLeft, ThemeKind::Adaptive, MonitorChoice::Active));
    }
}
