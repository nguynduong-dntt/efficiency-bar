//! An sRGB color with straight (non-premultiplied) alpha, plus the contrast
//! math used to pick readable text on any fill.

use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

pub const WHITE: Rgba = Rgba::rgb(255, 255, 255);
pub const BLACK: Rgba = Rgba::rgb(0, 0, 0);
/// Windows 11's primary text color on light surfaces.
pub const NEAR_BLACK: Rgba = Rgba::rgb(26, 26, 26);

impl Rgba {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Rgba {
        Rgba { r, g, b, a: 255 }
    }

    pub const fn with_alpha(self, a: u8) -> Rgba {
        Rgba { a, ..self }
    }

    /// Parse `#RRGGBB` or `#RRGGBBAA`.
    pub fn parse(s: &str) -> Result<Rgba, String> {
        let err = || format!("invalid color {s:?}: expected #RRGGBB or #RRGGBBAA");
        let hex = s.trim().strip_prefix('#').ok_or_else(err)?;
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(err());
        }
        let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).map_err(|_| err());
        match hex.len() {
            6 => Ok(Rgba::rgb(byte(0)?, byte(2)?, byte(4)?)),
            8 => Ok(Rgba { r: byte(0)?, g: byte(2)?, b: byte(4)?, a: byte(6)? }),
            _ => Err(err()),
        }
    }

    /// WCAG 2 relative luminance, 0 (black) to 1 (white).
    pub fn luminance(self) -> f32 {
        fn linear(c: u8) -> f32 {
            let c = c as f32 / 255.0;
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        }
        0.2126 * linear(self.r) + 0.7152 * linear(self.g) + 0.0722 * linear(self.b)
    }

    /// WCAG contrast ratio, 1 (identical) to 21 (black on white).
    pub fn contrast(self, other: Rgba) -> f32 {
        let (a, b) = (self.luminance() + 0.05, other.luminance() + 0.05);
        a.max(b) / a.min(b)
    }

    /// Blend the RGB channels `t` of the way toward `other`, keeping this alpha.
    pub fn mix(self, other: Rgba, t: f32) -> Rgba {
        let lerp = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
        Rgba { r: lerp(self.r, other.r), g: lerp(self.g, other.g), b: lerp(self.b, other.b), a: self.a }
    }

    /// The most readable text color on this fill: white or Windows' near-black,
    /// falling back to pure black on mid-tones where near-black would miss
    /// WCAG AA (4.5:1). White-or-black always clears ~4.58:1.
    pub fn best_text(self) -> Rgba {
        const AA: f32 = 4.5;
        let (on_white, on_near) = (self.contrast(WHITE), self.contrast(NEAR_BLACK));
        let (preferred, ratio) = if on_white >= on_near { (WHITE, on_white) } else { (NEAR_BLACK, on_near) };
        if ratio >= AA {
            preferred
        } else if on_white >= self.contrast(BLACK) {
            WHITE
        } else {
            BLACK
        }
    }

    /// Packed 0xAABBGGRR, the layout DWM's accent policy expects.
    pub fn to_abgr(self) -> u32 {
        (self.a as u32) << 24 | (self.b as u32) << 16 | (self.g as u32) << 8 | self.r as u32
    }
}

impl TryFrom<String> for Rgba {
    type Error = String;
    fn try_from(s: String) -> Result<Rgba, String> {
        Rgba::parse(&s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex() {
        assert_eq!(Rgba::parse("#2B5797").unwrap(), Rgba::rgb(0x2B, 0x57, 0x97));
        assert_eq!(Rgba::parse(" #ff000080 ").unwrap(), Rgba { r: 255, g: 0, b: 0, a: 0x80 });
    }

    #[test]
    fn rejects_bad_hex() {
        for bad in ["2B5797", "#2B57", "#GG0000", "#ééé", ""] {
            assert!(Rgba::parse(bad).is_err(), "{bad:?} should fail");
        }
    }

    #[test]
    fn black_on_white_is_21_to_1() {
        assert!((BLACK.contrast(WHITE) - 21.0).abs() < 0.01);
        assert!((WHITE.contrast(WHITE) - 1.0).abs() < 0.001);
    }

    #[test]
    fn picks_readable_text() {
        assert_eq!(Rgba::rgb(255, 230, 0).best_text(), NEAR_BLACK); // yellow
        assert_eq!(Rgba::rgb(0, 32, 96).best_text(), WHITE); // navy
        // Whatever we pick clears WCAG AA for large text on any gray.
        for v in (0..=255).step_by(5) {
            let c = Rgba::rgb(v, v, v);
            assert!(c.contrast(c.best_text()) >= 4.5, "gray {v}");
        }
    }

    #[test]
    fn mix_and_pack() {
        assert_eq!(BLACK.mix(WHITE, 0.5), Rgba::rgb(128, 128, 128));
        assert_eq!(Rgba { r: 1, g: 2, b: 3, a: 4 }.to_abgr(), 0x04030201);
    }
}
