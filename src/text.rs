//! Text rendering with cosmic-text (shaping plus system font fallback), drawn
//! straight into a tiny-skia pixmap with optional clipping and fade.

use crate::theme::color::Rgba;
use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, SwashCache, Weight};
use std::collections::HashMap;
use tiny_skia::{Mask, Pixmap};

/// Fitted (truncated) strings remembered between frames.
const FIT_CACHE_MAX: usize = 256;
/// Shaped lines remembered between frames (shaping is the costly part of
/// drawing text, and the island redraws the same few lines every frame).
const SHAPED_CACHE_MAX: usize = 128;

/// Windows 11's display face; cosmic-text falls back for missing glyphs.
const FAMILY: &str = "Segoe UI Variable Display";
/// Line box height relative to font size.
const LINE: f32 = 1.25;

pub struct TextRenderer {
    fonts: FontSystem,
    cache: SwashCache,
    /// (text, size bits, weight, max width bits) → fitted text.
    fitted: HashMap<(String, u32, u16, u32), String>,
    /// (text, size bits, weight) → the shaped line and its width.
    shaped: HashMap<(String, u32, u16), (Buffer, f32)>,
}

impl TextRenderer {
    /// Loads the system font database (takes a moment; do it once).
    pub fn new() -> TextRenderer {
        TextRenderer { fonts: FontSystem::new(), cache: SwashCache::new(), fitted: HashMap::new(), shaped: HashMap::new() }
    }

    /// `text`, shortened with "…" if needed to fit within `max_w` pixels.
    pub fn fit(&mut self, text: &str, size: f32, weight: u16, max_w: f32) -> String {
        let key = (text.to_string(), size.to_bits(), weight, max_w.to_bits());
        if let Some(hit) = self.fitted.get(&key) {
            return hit.clone();
        }
        let fitted = if Self::width(&self.shape(text, size, weight)) <= max_w {
            text.to_string()
        } else {
            // Binary search the longest prefix (on char boundaries) that fits with "…".
            let bounds: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
            let (mut lo, mut hi) = (0usize, bounds.len());
            while lo < hi {
                let mid = (lo + hi).div_ceil(2);
                let candidate = format!("{}…", text[..bounds[mid.min(bounds.len() - 1)]].trim_end());
                let fits = mid < bounds.len() && Self::width(&self.shape(&candidate, size, weight)) <= max_w;
                if fits { lo = mid } else { hi = mid - 1 }
            }
            if lo == 0 { "…".to_string() } else { format!("{}…", text[..bounds[lo]].trim_end()) }
        };
        if self.fitted.len() >= FIT_CACHE_MAX {
            self.fitted.clear();
        }
        self.fitted.insert(key, fitted.clone());
        fitted
    }

    fn shape(&mut self, text: &str, size: f32, weight: u16) -> Buffer {
        let mut buffer = Buffer::new(&mut self.fonts, Metrics::new(size, size * LINE));
        buffer.set_size(&mut self.fonts, None, None);
        let attrs = Attrs::new().family(Family::Name(FAMILY)).weight(Weight(weight));
        buffer.set_text(&mut self.fonts, text, attrs, Shaping::Advanced);
        buffer.shape_until_scroll(&mut self.fonts, false);
        buffer
    }

    fn width(buffer: &Buffer) -> f32 {
        buffer.layout_runs().map(|run| run.line_w).fold(0.0, f32::max)
    }

    /// Draw one line of text with its left edge at `x` and its line box
    /// vertically centered on `cy` (pixels). `x_align` 0 = left edge at x,
    /// 0.5 = centered on x, 1 = right edge at x. Coverage is multiplied by
    /// `mask` (if given) so text is clipped to the island shape.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        pm: &mut Pixmap,
        mask: Option<&Mask>,
        text: &str,
        x: f32,
        cy: f32,
        x_align: f32,
        size: f32,
        weight: u16,
        color: Rgba,
    ) {
        if text.is_empty() || color.a == 0 {
            return;
        }
        let key = (text.to_string(), size.to_bits(), weight);
        if !self.shaped.contains_key(&key) {
            if self.shaped.len() >= SHAPED_CACHE_MAX {
                self.shaped.clear();
            }
            let buffer = self.shape(text, size, weight);
            let width = Self::width(&buffer);
            self.shaped.insert(key.clone(), (buffer, width));
        }
        let (buffer, width) = &self.shaped[&key];
        let left = (x - width * x_align).round() as i32;
        let top = (cy - size * LINE / 2.0).round() as i32;

        let (pw, ph) = (pm.width() as i32, pm.height() as i32);
        let stride = pm.width() as usize;
        let mask_data = mask.map(|m| m.data());
        let data = pm.data_mut();
        let ink = cosmic_text::Color::rgba(color.r, color.g, color.b, 255);

        buffer.draw(&mut self.fonts, &mut self.cache, ink, |gx, gy, gw, gh, c| {
            // Glyph coverage × the color's own alpha (which carries fades).
            let coverage = c.a() as u32 * color.a as u32 / 255;
            if coverage == 0 {
                return;
            }
            for yy in gy..gy + gh as i32 {
                for xx in gx..gx + gw as i32 {
                    let (px, py) = (left + xx, top + yy);
                    if px < 0 || py < 0 || px >= pw || py >= ph {
                        continue;
                    }
                    let i = py as usize * stride + px as usize;
                    let a = match mask_data {
                        Some(m) => coverage * m[i] as u32 / 255,
                        None => coverage,
                    };
                    if a == 0 {
                        continue;
                    }
                    // Premultiplied source-over.
                    let o = i * 4;
                    let inv = 255 - a;
                    for (k, src) in [c.r(), c.g(), c.b()].into_iter().enumerate() {
                        data[o + k] = ((src as u32 * a + data[o + k] as u32 * inv) / 255) as u8;
                    }
                    data[o + 3] = (a + data[o + 3] as u32 * inv / 255) as u8;
                }
            }
        });
    }
}
