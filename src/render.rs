//! CPU rendering of the island with tiny-skia.

use crate::sources::media::Art;
use std::cell::RefCell;
use std::sync::Arc;
use crate::text::TextRenderer;
use crate::theme::Palette;
use crate::theme::color::Rgba;
use crate::ui::{Align, El, Glyph};
use tiny_skia::{
    FillRule, FilterQuality, LineCap, Mask, Paint, Path, PathBuilder, Pattern, Pixmap, PixmapPaint, SpreadMode, Stroke,
    Transform,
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
/// `radius` is in physical pixels; `scale` is DPI / 96. (The app redraws
/// just the changed area: `clear` plus `draw_island`.)
#[cfg(test)]
pub fn draw_frame(pm: &mut Pixmap, r: IslandRect, radius: f32, palette: &Palette, scale: f32) {
    pm.fill(tiny_skia::Color::TRANSPARENT);
    draw_island(pm, r, radius, palette, scale);
}

/// Whole-pixel area of the canvas, `x0..x1` by `y0..y1`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PxRect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl PxRect {
    /// The whole canvas.
    pub fn full(w: u32, h: u32) -> PxRect {
        PxRect { x0: 0, y0: 0, x1: w as i32, y1: h as i32 }
    }

    /// The pixels the island at `r` can touch (anti-aliased edges included),
    /// within a `w` by `h` canvas.
    pub fn around(r: IslandRect, w: u32, h: u32) -> PxRect {
        PxRect {
            x0: ((r.x - 2.0).floor() as i32).max(0),
            y0: ((r.y - 2.0).floor() as i32).max(0),
            x1: ((r.x + r.w + 2.0).ceil() as i32).min(w as i32),
            y1: ((r.y + r.h + 2.0).ceil() as i32).min(h as i32),
        }
    }

    pub fn union(self, o: PxRect) -> PxRect {
        PxRect { x0: self.x0.min(o.x0), y0: self.y0.min(o.y0), x1: self.x1.max(o.x1), y1: self.y1.max(o.y1) }
    }

    pub fn is_empty(self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0
    }
}

/// Make `area` of the canvas fully transparent.
pub fn clear(pm: &mut Pixmap, area: PxRect) {
    if area.is_empty() {
        return;
    }
    let stride = pm.width() as usize * 4;
    let (x0, x1) = (area.x0 as usize * 4, area.x1 as usize * 4);
    let data = pm.data_mut();
    for y in area.y0..area.y1 {
        let row = y as usize * stride;
        data[row + x0..row + x1].fill(0);
    }
}

/// The island's fill and border, over whatever is already in the canvas.
pub fn draw_island(pm: &mut Pixmap, r: IslandRect, radius: f32, palette: &Palette, scale: f32) {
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
                    Align::Center => 0.5,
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
                        // The picture pre-scaled to the tile's size in pixels:
                        // resampling the full-size image every frame was the
                        // most expensive part of drawing the island.
                        let (tw, th) = ((rect.w * scale).round().max(1.0) as u32, (rect.h * scale).round().max(1.0) as u32);
                        with_scaled(img, tw, th, |small| {
                            // Map its pixels onto the tile (in DIPs; `to_px` scales both).
                            let fit = Transform::from_row(
                                rect.w / small.width() as f32,
                                0.0,
                                0.0,
                                rect.h / small.height() as f32,
                                rect.x,
                                rect.y,
                            );
                            let mut art_paint = Paint::default();
                            art_paint.anti_alias = true;
                            art_paint.shader = Pattern::new(
                                small.as_ref(),
                                SpreadMode::Pad,
                                FilterQuality::Bilinear,
                                alpha.min(1.0),
                                fit,
                            );
                            pm.fill_path(&tile, &art_paint, FillRule::Winding, to_px, mask);
                        });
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
            El::Icon { cx, cy, s, glyph, color } => draw_glyph(pm, mask, *glyph, *cx, *cy, *s, fade(*color), to_px),
            El::SvSquare { rect, hue } => {
                let hue = *hue;
                fill_pixels(pm, px_rect(rect, r, scale), |u, v| Rgba::from_hsv(hue, u, 1.0 - v));
            }
            El::HueBar { rect } => {
                fill_pixels(pm, px_rect(rect, r, scale), |u, _| Rgba::from_hsv(u * 360.0, 1.0, 1.0));
            }
            El::AlphaBar { rect, color } => {
                let (rect_px, cell) = (px_rect(rect, r, scale), (6.0 * scale).max(3.0));
                let base = *color;
                fill_pixels_at(pm, rect_px, |u, _, x, y| {
                    // Checkerboard showing through the transparent end.
                    let light = ((x / cell) as i32 + (y / cell) as i32) % 2 == 0;
                    let check = if light { Rgba::rgb(204, 204, 204) } else { Rgba::rgb(150, 150, 150) };
                    check.mix(Rgba { a: 255, ..base }, u)
                });
            }
            El::Outline { rect, radius, width, color } => {
                if let Some(edge) = rounded_rect(rect.x, rect.y, rect.w, rect.h, *radius) {
                    set_rgba(&mut paint, fade(*color));
                    let stroke = Stroke { width: *width, ..Stroke::default() };
                    pm.stroke_path(&edge, &paint, &stroke, to_px, mask);
                }
            }
        }
    }
}

/// Pictures (album art, app icons) already scaled to the size they're shown
/// at, newest last. Shared across frames; only a few are on screen at once.
struct Scaled {
    src: Arc<Pixmap>,
    small: Pixmap,
}

const SCALED_MAX: usize = 8;

thread_local! {
    static SCALED: RefCell<Vec<Scaled>> = const { RefCell::new(Vec::new()) };
}

/// Run `f` with `img` scaled to `w` by `h` pixels (made once, then reused).
fn with_scaled(img: &Arc<Pixmap>, w: u32, h: u32, f: impl FnOnce(&Pixmap)) {
    SCALED.with_borrow_mut(|cache| {
        let hit = cache.iter().position(|s| Arc::ptr_eq(&s.src, img) && s.small.width() == w && s.small.height() == h);
        let i = match hit {
            Some(i) => i,
            None => {
                let Some(mut small) = Pixmap::new(w, h) else { return };
                let paint = PixmapPaint { quality: FilterQuality::Bicubic, ..PixmapPaint::default() };
                let fit = Transform::from_scale(w as f32 / img.width() as f32, h as f32 / img.height() as f32);
                small.draw_pixmap(0, 0, img.as_ref().as_ref(), &paint, fit, None);
                if cache.len() >= SCALED_MAX {
                    cache.remove(0);
                }
                cache.push(Scaled { src: img.clone(), small });
                cache.len() - 1
            }
        };
        f(&cache[i].small);
    });
}

/// A DIP rect on the island/window at `r` → whole canvas pixels (x0, y0, x1, y1).
fn px_rect(rect: &crate::ui::R, r: IslandRect, scale: f32) -> (i32, i32, i32, i32) {
    (
        (r.x + rect.x * scale).round() as i32,
        (r.y + rect.y * scale).round() as i32,
        (r.x + (rect.x + rect.w) * scale).round() as i32,
        (r.y + (rect.y + rect.h) * scale).round() as i32,
    )
}

/// Paint every pixel of a rect with `color(u, v)` (0..1 across and down).
fn fill_pixels(pm: &mut Pixmap, rect: (i32, i32, i32, i32), color: impl Fn(f32, f32) -> Rgba) {
    fill_pixels_at(pm, rect, |u, v, _, _| color(u, v));
}

/// Like `fill_pixels`, also passing the pixel position within the rect.
fn fill_pixels_at(pm: &mut Pixmap, (x0, y0, x1, y1): (i32, i32, i32, i32), color: impl Fn(f32, f32, f32, f32) -> Rgba) {
    let (pw, ph) = (pm.width() as i32, pm.height() as i32);
    let (w, h) = ((x1 - x0).max(1) as f32, (y1 - y0).max(1) as f32);
    let stride = pm.width() as usize;
    let data = pm.data_mut();
    for y in y0.max(0)..y1.min(ph) {
        for x in x0.max(0)..x1.min(pw) {
            let (lx, ly) = ((x - x0) as f32, (y - y0) as f32);
            let c = color(lx / (w - 1.0).max(1.0), ly / (h - 1.0).max(1.0), lx, ly);
            let i = (y as usize * stride + x as usize) * 4;
            data[i..i + 4].copy_from_slice(&[c.r, c.g, c.b, 255]);
        }
    }
}

/// An open arc between two angles (radians, 0 = 3 o'clock, clockwise).
fn arc_span(cx: f32, cy: f32, r: f32, from: f32, to: f32) -> Option<Path> {
    let steps = 24;
    let mut pb = PathBuilder::new();
    for i in 0..=steps {
        let a = from + (to - from) * i as f32 / steps as f32;
        let (x, y) = (cx + r * a.cos(), cy + r * a.sin());
        if i == 0 { pb.move_to(x, y) } else { pb.line_to(x, y) }
    }
    pb.finish()
}

/// The speaker cone shared by the speaker glyphs (occupies the left half).
fn speaker_cone(cx: f32, cy: f32, s: f32) -> Option<Path> {
    let mut pb = PathBuilder::new();
    pb.move_to(cx - s, cy - s * 0.3);
    pb.line_to(cx - s * 0.55, cy - s * 0.3);
    pb.line_to(cx - s * 0.05, cy - s * 0.8);
    pb.line_to(cx - s * 0.05, cy + s * 0.8);
    pb.line_to(cx - s * 0.55, cy + s * 0.3);
    pb.line_to(cx - s, cy + s * 0.3);
    pb.close();
    pb.finish()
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
        Glyph::Speaker { waves } => {
            if let Some(cone) = speaker_cone(cx, cy, s) {
                pm.fill_path(&cone, &paint, FillRule::Winding, t, mask);
            }
            let stroke = Stroke { width: s * 0.16, line_cap: LineCap::Round, ..Stroke::default() };
            let spread = 50f32.to_radians();
            for radius in [s * 0.45, s * 0.85].into_iter().take(waves as usize) {
                if let Some(wave) = arc_span(cx - s * 0.05, cy, radius, -spread, spread) {
                    pm.stroke_path(&wave, &paint, &stroke, t, mask);
                }
            }
        }
        Glyph::SpeakerMuted => {
            if let Some(cone) = speaker_cone(cx, cy, s) {
                pm.fill_path(&cone, &paint, FillRule::Winding, t, mask);
            }
            let (x, k) = (cx + s * 0.55, s * 0.3);
            let mut pb = PathBuilder::new();
            pb.move_to(x - k, cy - k);
            pb.line_to(x + k, cy + k);
            pb.move_to(x + k, cy - k);
            pb.line_to(x - k, cy + k);
            if let Some(path) = pb.finish() {
                let stroke = Stroke { width: s * 0.16, line_cap: LineCap::Round, ..Stroke::default() };
                pm.stroke_path(&path, &paint, &stroke, t, mask);
            }
        }
        Glyph::Battery { percent } => {
            // Outline, terminal nub, and a fill proportional to the charge.
            let (left, right) = (cx - s, cx + s * 0.8);
            let (top, h) = (cy - s * 0.55, s * 1.1);
            let line = s * 0.14;
            if let Some(body) = rounded_rect(left, top, right - left, h, s * 0.25) {
                let stroke = Stroke { width: line, ..Stroke::default() };
                pm.stroke_path(&body, &paint, &stroke, t, mask);
            }
            if let Some(nub) = rounded_rect(right + line, cy - s * 0.22, s * 0.15, s * 0.44, s * 0.06) {
                pm.fill_path(&nub, &paint, FillRule::Winding, t, mask);
            }
            let inset = s * 0.22;
            let full = right - left - 2.0 * inset;
            let level = (full * (percent.min(100) as f32 / 100.0)).max(s * 0.12);
            if let Some(fill) = rounded_rect(left + inset, top + inset, level, h - 2.0 * inset, s * 0.08) {
                pm.fill_path(&fill, &paint, FillRule::Winding, t, mask);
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

/// `to_bgra` for just `area` of the canvas (`out` is the whole canvas).
pub fn to_bgra_area(pm: &Pixmap, out: &mut [u8], area: PxRect) {
    if area.is_empty() {
        return;
    }
    let stride = pm.width() as usize * 4;
    let (x0, x1) = (area.x0 as usize * 4, area.x1 as usize * 4);
    let src = pm.data();
    for y in area.y0..area.y1 {
        let row = y as usize * stride;
        to_bgra_row(&src[row + x0..row + x1], &mut out[row + x0..row + x1]);
    }
}

fn to_bgra_row(src: &[u8], dst: &mut [u8]) {
    for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
        d.copy_from_slice(&[s[2], s[1], s[0], s[3]]);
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

    /// Redrawing only the old and new island areas must give the same pixels
    /// as redrawing the whole canvas.
    #[test]
    fn partial_redraw_matches_full_redraw() {
        let p = opaque(true);
        let (big, small) =
            (IslandRect { x: 20.0, y: 4.0, w: 250.0, h: 80.0 }, IslandRect { x: 100.5, y: 4.0, w: 90.3, h: 30.0 });
        let mut full = Pixmap::new(300, 100).unwrap();
        draw_frame(&mut full, big, 8.0, &p, 1.0);
        draw_frame(&mut full, small, 8.0, &p, 1.0);

        let mut part = Pixmap::new(300, 100).unwrap();
        draw_frame(&mut part, big, 8.0, &p, 1.0);
        clear(&mut part, PxRect::around(small, 300, 100).union(PxRect::around(big, 300, 100)));
        draw_island(&mut part, small, 8.0, &p, 1.0);
        assert!(full.data() == part.data());

        let (mut a, mut b) = (vec![0u8; 300 * 100 * 4], vec![0u8; 300 * 100 * 4]);
        to_bgra(&full, &mut a);
        to_bgra_area(&part, &mut b, PxRect::full(300, 100));
        assert!(a == b);
    }

    #[test]
    fn area_around_stays_inside_the_canvas() {
        let r = PxRect::around(IslandRect { x: 0.5, y: 0.0, w: 300.0, h: 100.0 }, 300, 100);
        assert_eq!(r, PxRect { x0: 0, y0: 0, x1: 300, y1: 100 });
        assert!(PxRect { x0: 5, y0: 5, x1: 5, y1: 9 }.is_empty());
    }
}
