//! Sample the wallpaper behind the island for the Adaptive theme.
//!
//! The wallpaper is decoded once (downscaled to at most 640 px) and cached
//! until its path or modification time changes, so re-sampling after a move
//! or settings change is cheap.

use super::color::Rgba;
use super::system;
use crate::placement::Rect;
use image::RgbImage;
use std::path::PathBuf;
use std::time::SystemTime;

/// Longest side of the cached, downscaled wallpaper.
const CACHE_SIZE: u32 = 640;

#[derive(Default)]
pub struct Wallpaper {
    key: Option<(PathBuf, SystemTime)>,
    image: Option<RgbImage>,
}

impl Wallpaper {
    /// Average color of the desktop inside `region` (screen coordinates) on a
    /// monitor occupying `monitor`. Falls back to the solid desktop color.
    pub fn sample(&mut self, monitor: Rect, region: Rect) -> Option<Rgba> {
        let Some(path) = system::wallpaper_path() else {
            return system::background_color();
        };
        let modified = std::fs::metadata(&path)
            .and_then(|m| m.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let key = (path, modified);
        if self.key.as_ref() != Some(&key) {
            self.image = load(&key.0);
            if self.image.is_none() {
                eprintln!("island: could not read wallpaper {}", key.0.display());
            }
            self.key = Some(key);
        }
        let Some(img) = &self.image else {
            return system::background_color();
        };

        let relative = Rect {
            left: region.left - monitor.left,
            top: region.top - monitor.top,
            right: region.right - monitor.left,
            bottom: region.bottom - monitor.top,
        };
        let size = (monitor.right - monitor.left, monitor.bottom - monitor.top);
        let (x0, y0, x1, y1) = fill_map(size, (img.width(), img.height()), relative);
        Some(average(img, x0, y0, x1, y1))
    }
}

fn load(path: &PathBuf) -> Option<RgbImage> {
    // Windows often stores the wallpaper as an extension-less "TranscodedWallpaper"
    // JPEG, so sniff the format from the content.
    let img = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.decode().ok()?;
    Some(img.thumbnail(CACHE_SIZE, CACHE_SIZE).to_rgb8())
}

/// Map a monitor-relative rectangle to wallpaper pixels, assuming the default
/// "Fill" fit: scaled to cover the screen, centered, overflow cropped.
/// Returns `(x0, y0, x1, y1)`, half-open, clamped, never empty.
fn fill_map(screen: (i32, i32), image: (u32, u32), r: Rect) -> (u32, u32, u32, u32) {
    let (sw, sh) = (screen.0.max(1) as f32, screen.1.max(1) as f32);
    let (iw, ih) = (image.0.max(1), image.1.max(1));
    let scale = (sw / iw as f32).max(sh / ih as f32);
    let off_x = (iw as f32 * scale - sw) / 2.0;
    let off_y = (ih as f32 * scale - sh) / 2.0;
    let map = |v: i32, off: f32, max: u32| (((v as f32 + off) / scale).floor().max(0.0) as u32).min(max);

    let x0 = map(r.left, off_x, iw - 1);
    let y0 = map(r.top, off_y, ih - 1);
    let x1 = map(r.right, off_x, iw).max(x0 + 1);
    let y1 = map(r.bottom, off_y, ih).max(y0 + 1);
    (x0, y0, x1, y1)
}

fn average(img: &RgbImage, x0: u32, y0: u32, x1: u32, y1: u32) -> Rgba {
    let (mut r, mut g, mut b, mut n) = (0u64, 0u64, 0u64, 0u64);
    for y in y0..y1 {
        for x in x0..x1 {
            let p = img.get_pixel(x, y).0;
            r += p[0] as u64;
            g += p[1] as u64;
            b += p[2] as u64;
            n += 1;
        }
    }
    let n = n.max(1);
    Rgba::rgb((r / n) as u8, (g / n) as u8, (b / n) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> Rect {
        Rect { left, top, right, bottom }
    }

    #[test]
    fn same_aspect_scales_directly() {
        // 1920×1080 screen, 960×540 image: everything halves.
        let got = fill_map((1920, 1080), (960, 540), rect(0, 0, 100, 100));
        assert_eq!(got, (0, 0, 50, 50));
    }

    #[test]
    fn wider_image_is_center_cropped() {
        // 1000×1000 screen, 2000×1000 image: scale 1, 500 px cropped each side.
        let got = fill_map((1000, 1000), (2000, 1000), rect(0, 0, 10, 10));
        assert_eq!(got, (500, 0, 510, 10));
    }

    #[test]
    fn out_of_bounds_is_clamped_and_never_empty() {
        let (x0, y0, x1, y1) = fill_map((100, 100), (50, 50), rect(200, 200, 300, 300));
        assert!(x0 < x1 && y0 < y1 && x1 <= 50 && y1 <= 50);
    }

    #[test]
    fn averages_region() {
        let mut img = RgbImage::new(4, 1);
        img.put_pixel(0, 0, image::Rgb([0, 0, 0]));
        img.put_pixel(1, 0, image::Rgb([200, 100, 50]));
        img.put_pixel(2, 0, image::Rgb([255, 255, 255]));
        assert_eq!(average(&img, 0, 0, 2, 1), Rgba::rgb(100, 50, 25));
    }
}
