//! User configuration, stored at `%APPDATA%\island\config.toml`.

use crate::placement::Anchor;
use serde::Deserialize;
use std::path::PathBuf;

/// Written to disk the first time Island runs.
const DEFAULT_TOML: &str = r#"# Island configuration. Sizes are in logical pixels (scaled with display DPI).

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
"#;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct Config {
    pub anchor: Anchor,
    pub margin: f32,
    pub width: f32,
    pub height: f32,
    pub corner_radius: f32,
    pub border: bool,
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
    fn bad_anchor_is_an_error() {
        assert!(parse(r#"anchor = "middle""#).is_err());
    }
}
