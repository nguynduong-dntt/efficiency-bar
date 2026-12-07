//! CPU rendering of the island with tiny-skia.

use crate::sources::media::Art;
use crate::text::TextRenderer;
use crate::theme::Palette;
use crate::theme::color::Rgba;
use crate::ui::{Align, El, Glyph};
use tiny_skia::{
    FillRule, FilterQuality, LineCap, Mask, Paint, Path, PathBuilder, Pattern, Pixmap, SpreadMode, Stroke, Transform,
};

fn set_rgba(paint: &mut Paint, c: Rgba) {
    paint.set_color_rgba8(c.r, c.g, c.b, c.a);
}

/// A rounded rectangle path. Corners are cubic Bézier quarter-circles.
pub fn rounded_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    let k = 0.552_284_8 * r; // Bézier control distance for a quarter circle
    let (l, t, rt, b) = (x, y, x + w, y + h);
    let mut pb = PathBuilder::new();
    pb.move_to(l + r, t);
    pb.line_to(rt - r, t);
    pb.cubic_to(rt - r + k, t, rt, t + r - k, rt, t + r);
    pb.line_to(rt, b - r);
    pb.cubic_to(rt, b - r + k, rt - r + k, b, rt - r, b);
    pb.line_to(l + r, b);
    pb.cubic_to(l + r - k, b, l, b - r + k, l, b - r);
    pb.line_to(l, t + r);
    pb.cubic_to(l, t + r - k, l + r - k, t, l + r, t);
    pb.close();
    pb.finish()
}

/// The island's rectangle on the canvas, in physical pixels (may be fractional
/// mid-animation; anti-aliasing keeps sub-pixel motion smooth).
#[derive(Debug, Clone, Copy)]
pub struct IslandRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Clear the canvas and draw the island in the given theme colors.
/// `radius` is in physical pixels; `scale` is DPI / 96.
pub fn draw_frame(pm: &mut Pixmap, r: IslandRect, radius: f32, palette: &Palette, scale: f32) {
    pm.fill(tiny_skia::Color::TRANSPARENT);
    if r.w < 1.0 || r.h < 1.0 {
        return;
    }

    let mut paint = Paint::default();
    paint.anti_alias = true;

    if let Some(shape) = rounded_rect(r.x, r.y, r.w, r.h, radius) {
        set_rgba(&mut paint, palette.fill);
        pm.fill_path(&shape, &paint, FillRule::Winding, Transform::identity(), None);
    }

    if let Some(border) = palette.border {
        // Stroke centred half a line-width inside the edge so it isn't clipped.
        let width = scale.max(1.0);
        let inset = width / 2.0;
        if let Some(edge) = rounded_rect(
            r.x + inset,
            r.y + inset,
            r.w - width,
            r.h - width,
            (radius - inset).max(0.0),
        ) {
            set_rgba(&mut paint, border);
            let stroke = Stroke { width, ..Stroke::default() };
            pm.stroke_path(&edge, &paint, &stroke, Transform::identity(), None);
        }
    }
}

/// A mask that clips content to the island's rounded shape.
pub fn island_mask(pm: &Pixmap, r: IslandRect, radius: f32) -> Option<Mask> {
    let mut mask = Mask::new(pm.width(), pm.height())?;
    let shape = rounded_rect(r.x, r.y, r.w, r.h, radius)?;
    mask.fill_path(&shape, FillRule::Winding, true, Transform::identity());
    Some(mask)
}

/// Draw laid-out content (island-local DIPs) onto the island at `r`,
/// clipped by `mask` and faded by `alpha` (0..=1).
pub fn draw_content(
    pm: &mut Pixmap,
    mask: Option<&Mask>,
    text: &mut TextRenderer,
    els: &[El],
    r: IslandRect,
    scale: f32,
    alpha: f32,
) {
    if alpha <= 0.0 {
        return;
    }
    let fade = |c: Rgba| c.with_alpha((c.a as f32 * alpha.min(1.0)).round() as u8);
    // Island-local DIPs → canvas pixels.
    let to_px = Transform::from_row(scale, 0.0, 0.0, scale, r.x, r.y);
    let mut paint = Paint::default();
    paint.anti_alias = true;

    for el in els {
        match el {
            El::Text { x, cy, size, weight, text: s, color, align, max_w } => {
                let x_align = match align {
                    Align::Left => 0.0,
                    Align::Right => 1.0,
                };
                let (px, py) = (r.x + x * scale, r.y + cy * scale);
                let fitted;
                let s = match max_w {
                    Some(m) => {
                        fitted = text.fit(s, size * scale, *weight, m * scale);
                        &fitted
                    }
                    None => s,
                };
                text.draw(pm, mask, s, px, py, x_align, size * scale, *weight, fade(*color));
            }
            El::Image { rect, art, radius, placeholder } => {
                let Some(tile) = rounded_rect(rect.x, rect.y, rect.w, rect.h, *radius) else { continue };
                match art {
                    Some(Art(img)) => {
                        // Map the art's pixels onto the tile (in DIPs; `to_px` scales both).
                        let fit = Transform::from_row(
                            rect.w / img.width() as f32,
                            0.0,
                            0.0,
                            rect.h / img.height() as f32,
                            rect.x,
                            rect.y,
                        );
                        let mut art_paint = Paint::default();
                        art_paint.anti_alias = true;
                        art_paint.shader =
                            Pattern::new(Pixmap::as_ref(img), SpreadMode::Pad, FilterQuality::Bicubic, alpha.min(1.0), fit);
                        pm.fill_path(&tile, &art_paint, FillRule::Winding, to_px, mask);
                    }
                    None => {
                        set_rgba(&mut paint, fade(*placeholder));
                        pm.fill_path(&tile, &paint, FillRule::Winding, to_px, mask);
                    }
                }
            }
            El::Bars { x, cy, h, t, playing, color } => {
                set_rgba(&mut paint, fade(*color));
                for i in 0..4 {
                    let fi = i as f32;
                    let amp = if *playing {
                        0.3 + 0.7 * ((t * (5.1 + fi * 1.7) + fi * 1.3).sin().abs())
                    } else {
                        0.25
                    };
                    let bh = (h * amp).max(3.0);
                    let bx = x + fi * 5.5;
                    if let Some(bar) = rounded_rect(bx, cy - bh / 2.0, 3.0, bh, 1.5) {
                        pm.fill_path(&bar, &paint, FillRule::Winding, to_px, mask);
                    }
                }
            }
            El::Progress { rect, frac, color, track } => {
                let radius = rect.h / 2.0;
                if let Some(full) = rounded_rect(rect.x, rect.y, rect.w, rect.h, radius) {
                    set_rgba(&mut paint, fade(*track));
                    pm.fill_path(&full, &paint, FillRule::Winding, to_px, mask);
                }
                let done = (rect.w * frac.clamp(0.0, 1.0)).max(rect.h);
                if let Some(part) = rounded_rect(rect.x, rect.y, done, rect.h, radius) {
                    set_rgba(&mut paint, fade(*color));
                    pm.fill_path(&part, &paint, FillRule::Winding, to_px, mask);
                }
            }
            El::Ring { cx, cy, r: radius, width, progress, color, track } => {
                let stroke = Stroke { width: *width, line_cap: LineCap::Round, ..Stroke::default() };
                if let Some(circle) = PathBuilder::from_circle(*cx, *cy, *radius) {
                    set_rgba(&mut paint, fade(*track));
                    pm.stroke_path(&circle, &paint, &stroke, to_px, mask);
                }
                if let Some(arc) = arc(*cx, *cy, *radius, *progress) {
                    set_rgba(&mut paint, fade(*color));
                    pm.stroke_path(&arc, &paint, &stroke, to_px, mask);
                }
            }
            El::Button { rect, fill, label, glyph, fg, .. } => {
                if let Some(shape) = rounded_rect(rect.x, rect.y, rect.w, rect.h, button_radius(rect.w, rect.h)) {
                    set_rgba(&mut paint, fade(*fill));
                    pm.fill_path(&shape, &paint, FillRule::Winding, to_px, mask);
                }
                let (cx, cy) = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
                if let Some(g) = glyph {
                    draw_glyph(pm, mask, *g, cx, cy, rect.h * GLYPH_SCALE, fade(*fg), to_px);
                }
                if let Some(s) = label {
                    let (px, py) = (r.x + cx * scale, r.y + cy * scale);
                    text.draw(pm, mask, s, px, py, 0.5, 13.0 * scale, 600, fade(*fg));
                }
            }
        }
    }
}

/// Glyph half-size as a fraction of its button's height: the icon spans
/// about 44% of the button, leaving generous padding around it.
const GLYPH_SCALE: f32 = 0.22;

/// Corner radius for buttons: square icon buttons get Windows 11-style
/// rounded corners (like the island itself), wide chips a fixed 8 DIPs.
fn button_radius(w: f32, h: f32) -> f32 {
    if (w - h).abs() < 0.5 { (h * 0.25).min(12.0) } else { 8.0 }
}

/// A clockwise arc from 12 o'clock covering `progress` of the circle,
/// as a fine polyline (smooth once anti-aliased).
fn arc(cx: f32, cy: f32, r: f32, progress: f32) -> Option<Path> {
    let p = progress.clamp(0.0, 1.0);
    if p <= 0.0 {
        return None;
    }
    let steps = ((p * 96.0).ceil() as usize).max(2);
    let mut pb = PathBuilder::new();
    for i in 0..=steps {
        let a = -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * p * i as f32 / steps as f32;
        let (x, y) = (cx + r * a.cos(), cy + r * a.sin());
        if i == 0 { pb.move_to(x, y) } else { pb.line_to(x, y) }
    }
    pb.finish()
}

/// Icon glyphs, `s` = half-size, centered on (cx, cy).
#[allow(clippy::too_many_arguments)]
fn draw_glyph(pm: &mut Pixmap, mask: Option<&Mask>, g: Glyph, cx: f32, cy: f32, s: f32, color: Rgba, t: Transform) {
    let mut paint = Paint::default();
    paint.anti_alias = true;
    set_rgba(&mut paint, color);
    match g {
        Glyph::Play => {
            // Optically centered: nudge right since the triangle's mass is left.
            let mut pb = PathBuilder::new();
            pb.move_to(cx - s * 0.7, cy - s);
            pb.line_to(cx + s * 1.0, cy);
            pb.line_to(cx - s * 0.7, cy + s);
            pb.close();
            if let Some(path) = pb.finish() {
                pm.fill_path(&path, &paint, FillRule::Winding, t, mask);
            }
        }
        Glyph::Pause => {
            for x in [cx - s * 0.75, cx + s * 0.25] {
                if let Some(bar) = rounded_rect(x, cy - s, s * 0.5, s * 2.0, s * 0.15) {
                    pm.fill_path(&bar, &paint, FillRule::Winding, t, mask);
                }
            }
        }
        Glyph::Previous | Glyph::Next => {
            // A triangle plus a bar, pointing left (previous) or right (next).
            let dir = if g == Glyph::Next { 1.0 } else { -1.0 };
            let k = s * 0.8;
            let mut pb = PathBuilder::new();
            pb.move_to(cx - dir * k * 0.8, cy - k);
            pb.line_to(cx + dir * k * 0.6, cy);
            pb.line_to(cx - dir * k * 0.8, cy + k);
            pb.close();
            if let Some(path) = pb.finish() {
                pm.fill_path(&path, &paint, FillRule::Winding, t, mask);
            }
            let bar_x = if dir > 0.0 { cx + k * 0.6 } else { cx - k * 0.6 - k * 0.3 };
            if let Some(bar) = rounded_rect(bar_x, cy - k, k * 0.3, k * 2.0, k * 0.1) {
                pm.fill_path(&bar, &paint, FillRule::Winding, t, mask);
            }
        }
        Glyph::Close => {
            let k = s * 0.75;
            let mut pb = PathBuilder::new();
            pb.move_to(cx - k, cy - k);
            pb.line_to(cx + k, cy + k);
            pb.move_to(cx + k, cy - k);
            pb.line_to(cx - k, cy + k);
            if let Some(path) = pb.finish() {
                let stroke = Stroke { width: 2.0, line_cap: LineCap::Round, ..Stroke::default() };
                pm.stroke_path(&path, &paint, &stroke, t, mask);
            }
        }
    }
}

/// Copy tiny-skia's premultiplied RGBA into the premultiplied BGRA layout
/// that `UpdateLayeredWindow` expects.
pub fn to_bgra(pm: &Pixmap, out: &mut [u8]) {
    for (dst, src) in out.chunks_exact_mut(4).zip(pm.data().chunks_exact(4)) {
        dst[0] = src[2];
        dst[1] = src[1];
        dst[2] = src[0];
        dst[3] = src[3];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha(pm: &Pixmap, x: u32, y: u32) -> u8 {
        pm.pixel(x, y).unwrap().alpha()
    }

    fn opaque(border: bool) -> Palette {
        Palette {
            fill: Rgba::rgb(18, 18, 18),
            border: border.then_some(Rgba::rgb(255, 255, 255).with_alpha(28)),
            text: Rgba::rgb(255, 255, 255),
            backdrop: None,
        }
    }

    #[test]
    fn corners_are_transparent_and_body_is_opaque() {
        let mut pm = Pixmap::new(300, 100).unwrap();
        let r = IslandRect { x: 50.0, y: 0.0, w: 200.0, h: 36.0 };
        draw_frame(&mut pm, r, 8.0, &opaque(true), 1.0);
        assert_eq!(alpha(&pm, 50, 0), 0);
        assert_eq!(alpha(&pm, 249, 0), 0);
        assert_eq!(alpha(&pm, 50, 35), 0);
        assert_eq!(alpha(&pm, 249, 35), 0);
        assert_eq!(alpha(&pm, 150, 18), 255);
        // Straight edges away from corners are fully covered.
        assert_eq!(alpha(&pm, 150, 0), 255);
        // Outside the island the canvas is clear (click-through).
        assert_eq!(alpha(&pm, 10, 50), 0);
        assert_eq!(alpha(&pm, 150, 60), 0);
    }

    #[test]
    fn redraw_clears_previous_frame() {
        let mut pm = Pixmap::new(300, 100).unwrap();
        let p = opaque(false);
        draw_frame(&mut pm, IslandRect { x: 0.0, y: 0.0, w: 300.0, h: 100.0 }, 8.0, &p, 1.0);
        draw_frame(&mut pm, IslandRect { x: 100.0, y: 0.0, w: 100.0, h: 30.0 }, 8.0, &p, 1.0);
        assert_eq!(alpha(&pm, 50, 80), 0);
    }

    #[test]
    fn radius_is_capped_by_height() {
        // A radius larger than half the height must not produce an invalid path.
        assert!(rounded_rect(0.0, 0.0, 100.0, 20.0, 50.0).is_some());
    }

    #[test]
    fn bgra_swaps_red_and_blue() {
        let mut pm = Pixmap::new(1, 1).unwrap();
        pm.fill(tiny_skia::Color::from_rgba8(10, 20, 30, 255));
        let mut out = [0u8; 4];
        to_bgra(&pm, &mut out);
        assert_eq!(out, [30, 20, 10, 255]);
    }
}
