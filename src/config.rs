//! User configuration, stored at `%APPDATA%\island\config.toml`.

use crate::placement::Anchor;
use crate::taskbar::Slot;
use crate::theme::ThemeKind;
use crate::theme::color::Rgba;
use serde::Deserialize;
use std::path::PathBuf;

/// Written to disk the first time Island runs.
const DEFAULT_TOML: &str = r##"# Island configuration. Sizes are in logical pixels (scaled with display DPI).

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

# opaque   - solid dark/light surface, follows Windows light/dark mode
# blur     - acrylic: blurs whatever is behind the island
# clear    - no fill, just an outline
# solid    - the color below
# adaptive - tinted from your wallpaper, with contrasting text
theme = "opaque"

# Fill for the "solid" theme: #RRGGBB, or #RRGGBBAA for transparency.
color = "#2B5797"

# Dock the island inside the taskbar instead of at `anchor`
# (toggle any time with Ctrl+Alt+B). It expands upward out of the taskbar.
taskbar = false

# Where in the taskbar: auto | left | center | right
# (auto = next to the tray, or centered if your taskbar icons are left-aligned)
taskbar_slot = "auto"
"##;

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
    pub color: Rgba,
    pub taskbar: bool,
    pub taskbar_slot: Slot,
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
            color: Rgba::rgb(0x2B, 0x57, 0x97),
            taskbar: false,
            taskbar_slot: Slot::Auto,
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
        self
    }
}

pub fn path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|dir| PathBuf::from(dir).join("island").join("config.toml"))
}

/// Load the config, creating the default file if none exists.
/// Parse errors are reported and fall back to defaults.
pub fn load() -> Config {
    let Some(path) = path() else {
        return Config::default();
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => match parse(&text) {
            Ok(cfg) => cfg,
            Err(e) => {
                eprintln!("island: error in {}: {e}\nUsing defaults.", path.display());
                Config::default()
            }
        },
        Err(_) => {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            if let Err(e) = std::fs::write(&path, DEFAULT_TOML) {
                eprintln!("island: could not write {}: {e}", path.display());
            }
            Config::default()
        }
    }
}

fn parse(text: &str) -> Result<Config, toml::de::Error> {
    toml::from_str::<Config>(text).map(Config::sanitized)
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
        assert_eq!(cfg.theme, ThemeKind::Solid);
        assert_eq!(cfg.color, Rgba::rgb(0xFF, 0x88, 0x00));
        assert!(parse(r#"color = "orange""#).is_err());
        assert!(parse(r#"theme = "glass""#).is_err());
    }

    #[test]
    fn taskbar_options() {
        let cfg = parse("taskbar = true\ntaskbar_slot = \"center\"").unwrap();
        assert!(cfg.taskbar);
        assert_eq!(cfg.taskbar_slot, Slot::Center);
        assert!(parse(r#"taskbar_slot = "middle""#).is_err());
    }

    #[test]
    fn bad_anchor_is_an_error() {
        assert!(parse(r#"anchor = "middle""#).is_err());
    }
}
