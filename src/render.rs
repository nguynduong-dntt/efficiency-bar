//! CPU rendering of the island with tiny-skia.

use crate::theme::Palette;
use crate::theme::color::Rgba;
use tiny_skia::{FillRule, Paint, Path, PathBuilder, Pixmap, Stroke, Transform};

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
