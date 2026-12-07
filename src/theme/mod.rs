//! Themes: turn the user's choice plus live system state (dark mode, accent
//! color, wallpaper) into the concrete colors the renderer draws with.

pub mod adaptive;
pub mod color;
pub mod system;

use color::{BLACK, NEAR_BLACK, Rgba, WHITE};
use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeKind {
    /// Solid near-black or near-white, following Windows light/dark mode.
    #[default]
    Opaque,
    /// Acrylic: blurs whatever is behind the island.
    Blur,
    /// No fill, just an outline (and, from M4, content with a soft shadow).
    Clear,
    /// A fill color you pick (`color` in the config). Older configs call it "solid".
    #[serde(alias = "solid")]
    Accent,
    /// Tinted from the wallpaper behind the island, with contrasting text.
    Adaptive,
}

impl ThemeKind {
    pub const ALL: [ThemeKind; 5] =
        [ThemeKind::Opaque, ThemeKind::Blur, ThemeKind::Clear, ThemeKind::Accent, ThemeKind::Adaptive];

    /// The config-file spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            ThemeKind::Opaque => "opaque",
            ThemeKind::Blur => "blur",
            ThemeKind::Clear => "clear",
            ThemeKind::Accent => "accent",
            ThemeKind::Adaptive => "adaptive",
        }
    }

    /// Menu label.
    pub fn label(self) -> &'static str {
        match self {
            ThemeKind::Opaque => "Opaque",
            ThemeKind::Blur => "Blur",
            ThemeKind::Clear => "Clear",
            ThemeKind::Accent => "Accent color",
            ThemeKind::Adaptive => "Adaptive (wallpaper)",
        }
    }

    /// Short label for buttons.
    pub fn short(self) -> &'static str {
        match self {
            ThemeKind::Adaptive => "Adaptive",
            ThemeKind::Accent => "Accent",
            t => t.label(),
        }
    }

    pub fn next(self) -> ThemeKind {
        let i = Self::ALL.iter().position(|t| *t == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }
}

/// Light or dark surfaces: follow Windows, or force one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    #[default]
    System,
    Light,
    Dark,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::System, Mode::Light, Mode::Dark];

    pub fn as_str(self) -> &'static str {
        match self {
            Mode::System => "system",
            Mode::Light => "light",
            Mode::Dark => "dark",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Mode::System => "System",
            Mode::Light => "Light",
            Mode::Dark => "Dark",
        }
    }

    /// Dark surfaces, given whether Windows itself is in dark mode.
    pub fn is_dark(self, system_dark: bool) -> bool {
        match self {
            Mode::System => system_dark,
            Mode::Light => false,
            Mode::Dark => true,
        }
    }
}

/// Everything theme resolution depends on.
#[derive(Debug, Clone, Copy)]
pub struct Inputs {
    /// Dark surfaces (Windows' mode, or the one you forced).
    pub dark: bool,
    /// The Windows accent color.
    pub accent: Rgba,
    /// The configured fill for the Accent theme.
    pub solid: Rgba,
    /// Average wallpaper color behind the island, if it could be read.
    pub wallpaper: Option<Rgba>,
    /// The configured hairline border setting.
    pub border: bool,
    /// Blur theme: 0 = clear glass … 100 = solid surface.
    pub blur_opacity: u8,
}

/// The acrylic tint's alpha for a blur opacity (0..=100): 0 keeps Windows'
/// own light glass tint, 100 is fully solid.
pub fn blur_tint_alpha(opacity: u8, dark: bool) -> u8 {
    let base = if dark { 0x18 } else { 0x30 } as f32;
    let t = opacity.min(100) as f32 / 100.0;
    (base + (255.0 - base) * t).round() as u8
}

/// Concrete colors for one frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    /// Island fill. Its alpha is always ≥ 1 so the island still catches clicks.
    pub fill: Rgba,
    pub border: Option<Rgba>,
    /// Primary text/icon color (used from M4 when content arrives).
    #[allow(dead_code)]
    pub text: Rgba,
    /// Acrylic tint for the blur backdrop window, or `None` for no backdrop.
    pub backdrop: Option<Rgba>,
}

pub fn resolve(kind: ThemeKind, inp: &Inputs) -> Palette {
    // Windows 11 flyout surfaces and their primary text colors.
    let (surface, fg) = if inp.dark {
        (Rgba::rgb(18, 18, 18), WHITE)
    } else {
        (Rgba::rgb(243, 243, 243), NEAR_BLACK)
    };
    let hairline = fg.with_alpha(28);

    // A colored fill gets text and a hairline that contrast with it.
    let on_fill = |fill: Rgba| {
        let text = fill.best_text();
        Palette { fill, border: Some(text.with_alpha(32)), text, backdrop: None }
    };

    let mut p = match kind {
        ThemeKind::Opaque => Palette { fill: surface, border: Some(hairline), text: fg, backdrop: None },
        ThemeKind::Blur => Palette {
            // The acrylic window does the tinting; this barely-there fill only
            // keeps the island clickable.
            fill: surface.with_alpha(10),
            border: Some(hairline),
            text: fg,
            // Windows already darkens/lightens acrylic to match the mode (like
            // the Start menu); the opacity setting adds tint on top, up to solid.
            backdrop: Some(surface.with_alpha(blur_tint_alpha(inp.blur_opacity, inp.dark))),
        },
        ThemeKind::Clear => Palette {
            fill: surface.with_alpha(1),
            border: Some(fg.with_alpha(70)),
            text: fg,
            backdrop: None,
        },
        ThemeKind::Accent => on_fill(Rgba { a: inp.solid.a.max(1), ..inp.solid }),
        ThemeKind::Adaptive => {
            let base = inp.wallpaper.unwrap_or(inp.accent);
            // Nudge toward the mode's surface so the island reads as a distinct
            // object while still belonging to the wallpaper.
            let toward = if inp.dark { BLACK } else { WHITE };
            on_fill(base.mix(toward, 0.18).with_alpha(255))
        }
    };

    // Clear always keeps its outline, otherwise there'd be nothing to see.
    if !inp.border && kind != ThemeKind::Clear {
        p.border = None;
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs(dark: bool) -> Inputs {
        Inputs {
            dark,
            accent: Rgba::rgb(0, 120, 212),
            solid: Rgba::rgb(0x2B, 0x57, 0x97),
            wallpaper: None,
            border: true,
            blur_opacity: 0,
        }
    }

    #[test]
    fn blur_opacity_runs_from_glass_to_solid() {
        assert_eq!(blur_tint_alpha(0, true), 0x18);
        assert_eq!(blur_tint_alpha(100, true), 255);
        assert_eq!(blur_tint_alpha(100, false), 255);
        assert!(blur_tint_alpha(50, true) > blur_tint_alpha(25, true));
        assert_eq!(blur_tint_alpha(250, true), 255); // clamped
    }

    #[test]
    fn mode_forces_light_or_dark() {
        assert!(Mode::System.is_dark(true) && !Mode::System.is_dark(false));
        assert!(!Mode::Light.is_dark(true));
        assert!(Mode::Dark.is_dark(false));
    }

    #[test]
    fn old_solid_name_still_loads() {
        #[derive(Deserialize)]
        struct T {
            theme: ThemeKind,
        }
        let t: T = toml::from_str(r#"theme = "solid""#).unwrap();
        assert_eq!(t.theme, ThemeKind::Accent);
        assert_eq!(ThemeKind::Accent.as_str(), "accent");
    }

    #[test]
    fn opaque_follows_light_and_dark() {
        let dark = resolve(ThemeKind::Opaque, &inputs(true));
        let light = resolve(ThemeKind::Opaque, &inputs(false));
        assert!(dark.fill.luminance() < 0.05);
        assert!(light.fill.luminance() > 0.8);
        assert!(dark.fill.contrast(dark.text) > 7.0);
        assert!(light.fill.contrast(light.text) > 7.0);
    }

    #[test]
    fn only_blur_has_a_backdrop() {
        for kind in ThemeKind::ALL {
            let p = resolve(kind, &inputs(true));
            assert_eq!(p.backdrop.is_some(), kind == ThemeKind::Blur, "{kind:?}");
        }
    }

    #[test]
    fn every_theme_stays_clickable() {
        let mut inp = inputs(true);
        inp.solid = Rgba::rgb(10, 20, 30).with_alpha(0);
        for kind in ThemeKind::ALL {
            assert!(resolve(kind, &inp).fill.a >= 1, "{kind:?}");
        }
    }

    #[test]
    fn border_setting_respected_except_clear() {
        let mut inp = inputs(false);
        inp.border = false;
        for kind in ThemeKind::ALL {
            let p = resolve(kind, &inp);
            assert_eq!(p.border.is_some(), kind == ThemeKind::Clear, "{kind:?}");
        }
    }

    #[test]
    fn colored_fills_get_readable_text() {
        let mut inp = inputs(true);
        for c in [Rgba::rgb(255, 230, 0), Rgba::rgb(0, 32, 96), Rgba::rgb(128, 128, 128)] {
            inp.solid = c;
            inp.wallpaper = Some(c);
            for kind in [ThemeKind::Accent, ThemeKind::Adaptive] {
                let p = resolve(kind, &inp);
                assert!(p.fill.contrast(p.text) >= 4.5, "{kind:?} on {c:?}");
            }
        }
    }

    #[test]
    fn adaptive_falls_back_to_accent() {
        let p = resolve(ThemeKind::Adaptive, &inputs(true));
        // Accent is blue: the fill must stay clearly blue-ish.
        assert!(p.fill.b > p.fill.r && p.fill.b > p.fill.g);
    }

    #[test]
    fn next_cycles_all_themes() {
        let mut t = ThemeKind::Opaque;
        for _ in 0..ThemeKind::ALL.len() {
            t = t.next();
        }
        assert_eq!(t, ThemeKind::Opaque);
    }
}
