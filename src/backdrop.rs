//! The acrylic "Blur" backdrop: a plain popup window sitting directly beneath
//! the island's content window, given DWM's acrylic blur via
//! `SetWindowCompositionAttribute`.
//!
//! A layered window (which the content window must be, for per-pixel alpha)
//! can't host a DWM backdrop itself, hence the split. On Windows 11, DWM
//! ignores window regions when drawing acrylic, so the corners are rounded by
//! DWM itself (the corner preference, 8 px or 4 px) and the backdrop is inset
//! far enough that its corners stay inside the island's own curve. Windows 10
//! has no corner preference but does clip acrylic to a window region, so there
//! the backdrop gets a rounded region matching the island's curve instead.
//! The content window fully covers it, so it never takes clicks.

use crate::theme::color::Rgba;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DWMWINDOWATTRIBUTE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, Error, Result, s, w};

const WCA_ACCENT_POLICY: u32 = 19;
const ACCENT_ENABLE_ACRYLICBLURBEHIND: u32 = 4;
/// Use `gradient_color` as the acrylic tint.
const ACCENT_FLAG_GRADIENT: u32 = 2;

#[repr(C)]
struct AccentPolicy {
    accent_state: u32,
    accent_flags: u32,
    gradient_color: u32,
    animation_id: u32,
}

#[repr(C)]
struct CompositionAttribData {
    attribute: u32,
    data: *mut std::ffi::c_void,
    size: usize,
}

type SetWindowCompositionAttribute = unsafe extern "system" fn(HWND, *mut CompositionAttribData) -> BOOL;

const DWMWA_WINDOW_CORNER_PREFERENCE: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(33);
const DWMWA_BORDER_COLOR: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(34);
const DWMWCP_ROUND: u32 = 2;
const DWMWCP_ROUNDSMALL: u32 = 3;
const DWMWA_COLOR_NONE: u32 = 0xFFFF_FFFE;

/// DWM's corner radius (in DIPs) used for an island with `radius` DIP corners:
/// the small 4 px rounding for tight corners, the standard 8 px otherwise.
pub fn dwm_corner_radius(radius: f32) -> f32 {
    if radius < 6.0 { 4.0 } else { 8.0 }
}

/// How far to inset the backdrop (radius `inner`) inside the island
/// (radius `outer`) so its rounded corner never pokes outside the island's
/// curve, and never less than `min` (the border width).
///
/// Geometry: the backdrop's corner arc is tangent to the outer curve along the
/// diagonal when `inset = (outer - inner) * (1 - 1/√2)`.
pub fn corner_inset(outer: f32, inner: f32, min: f32) -> f32 {
    ((outer - inner) * (1.0 - std::f32::consts::FRAC_1_SQRT_2)).max(min)
}

extern "system" fn backdrop_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        // Never take focus.
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Backdrop {
    hwnd: HWND,
    /// DWM rounds the corners (Windows 11); otherwise a window region does.
    dwm_rounds: bool,
}

thread_local! {
    /// The rounded region last applied (width, height, radius), to skip
    /// rebuilding it while the island holds still.
    static REGION: std::cell::Cell<Option<(i32, i32, i32)>> = const { std::cell::Cell::new(None) };
}

/// The backdrop's on-screen rectangle, in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    /// Corner radius in pixels, used where DWM can't round the corners.
    pub radius: i32,
}

impl Backdrop {
    /// `radius` is the island's configured corner radius in DIPs.
    pub fn create(instance: HINSTANCE, radius: f32) -> Result<Backdrop> {
        unsafe {
            let class = w!("IslandBackdrop");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(backdrop_proc),
                hInstance: instance,
                lpszClassName: class,
                // GDI black has zero alpha, so DWM shows the acrylic through it.
                hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
                ..Default::default()
            };
            if RegisterClassW(&wc) == 0 {
                return Err(Error::from_win32());
            }
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class,
                w!("Island backdrop"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(instance),
                None,
            )?;

            let mut backdrop = Backdrop { hwnd, dwm_rounds: false };
            backdrop.dwm_rounds = backdrop.set_corners(radius);
            let none = DWMWA_COLOR_NONE;
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &none as *const u32 as *const _, size_of::<u32>() as u32);
            Ok(backdrop)
        }
    }

    /// Whether DWM rounds the corners (Windows 11). If not, `place` clips the
    /// backdrop to a rounded region, so it can follow the island's own curve.
    pub fn dwm_rounds(&self) -> bool {
        self.dwm_rounds
    }

    /// Let DWM round the corners smoothly (Windows 11): small corners for a
    /// tight `radius` (DIPs), standard ones otherwise. False where Windows
    /// can't (Windows 10).
    pub fn set_corners(&self, radius: f32) -> bool {
        let corners = if dwm_corner_radius(radius) < 8.0 { DWMWCP_ROUNDSMALL } else { DWMWCP_ROUND };
        let result = unsafe {
            DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &corners as *const u32 as *const _,
                size_of::<u32>() as u32,
            )
        };
        match result {
            Ok(()) => true,
            Err(e) => {
                eprintln!("island: DWM can't round the blur's corners (Windows 10?), using a region: {e}");
                false
            }
        }
    }

    /// Turn on acrylic with the given tint (alpha = tint strength).
    /// Returns false if this Windows build doesn't support it.
    pub fn set_tint(&self, tint: Rgba) -> bool {
        unsafe {
            let Ok(user32) = GetModuleHandleW(w!("user32.dll")) else {
                return false;
            };
            let Some(proc) = GetProcAddress(user32, s!("SetWindowCompositionAttribute")) else {
                return false;
            };
            // SAFETY: undocumented but stable user32 export with this signature.
            let set: SetWindowCompositionAttribute = std::mem::transmute(proc);
            let mut policy = AccentPolicy {
                accent_state: ACCENT_ENABLE_ACRYLICBLURBEHIND,
                accent_flags: ACCENT_FLAG_GRADIENT,
                gradient_color: tint.to_abgr(),
                animation_id: 0,
            };
            let mut data = CompositionAttribData {
                attribute: WCA_ACCENT_POLICY,
                data: &mut policy as *mut AccentPolicy as *mut _,
                size: size_of::<AccentPolicy>(),
            };
            set(self.hwnd, &mut data).as_bool()
        }
    }

    /// Move/resize the backdrop and keep it directly below `above`.
    /// (The caller only places it when it has a size, and hides it otherwise,
    /// so its shown/hidden state stays in step.)
    pub fn place(&self, above: HWND, p: Placement, show: bool) {
        unsafe {
            let mut flags = SWP_NOACTIVATE | SWP_NOOWNERZORDER;
            if show {
                flags |= SWP_SHOWWINDOW;
            }
            let _ = SetWindowPos(self.hwnd, Some(above), p.x, p.y, p.w, p.h, flags);
            if !self.dwm_rounds {
                self.set_region(p.w, p.h, p.radius);
            }
        }
    }

    /// Clip the backdrop to a rounded rectangle (Windows 10's acrylic follows it).
    fn set_region(&self, w: i32, h: i32, radius: i32) {
        if REGION.get() == Some((w, h, radius)) {
            return;
        }
        unsafe {
            // CreateRoundRectRgn's right/bottom edges are exclusive and its
            // corner size is the ellipse's diameter.
            let rgn = CreateRoundRectRgn(0, 0, w + 1, h + 1, 2 * radius, 2 * radius);
            // On success the window owns the region; on failure free it.
            if SetWindowRgn(self.hwnd, Some(rgn), true) == 0 {
                let _ = DeleteObject(rgn.into());
                return;
            }
        }
        REGION.set(Some((w, h, radius)));
    }

    /// Keep the backdrop directly below `above` without moving it.
    pub fn restack(&self, above: HWND) {
        unsafe {
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
            let _ = SetWindowPos(self.hwnd, Some(above), 0, 0, 0, 0, flags);
        }
    }

    pub fn hide(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_radii_only_need_the_border_inset() {
        assert_eq!(corner_inset(16.0, 16.0, 2.0), 2.0);
    }

    #[test]
    fn rounder_island_needs_deeper_inset() {
        // 32 px island corners over 16 px DWM corners (16 DIP config at 200%).
        let inset = corner_inset(32.0, 16.0, 2.0);
        assert!((inset - 4.686).abs() < 0.01, "{inset}");
    }

    #[test]
    fn inset_backdrop_corner_stays_inside_island_curve() {
        for (outer, inner) in [(8.0, 4.0), (16.0, 8.0), (32.0, 16.0), (24.0, 8.0)] {
            let d = corner_inset(outer, inner, 0.0);
            // Outermost point of the backdrop's corner arc, on the diagonal.
            let p = d + inner - inner * std::f32::consts::FRAC_1_SQRT_2;
            let dist = ((outer - p) * (outer - p) * 2.0).sqrt();
            assert!(dist <= outer + 1e-3, "outer {outer} inner {inner}: {dist}");
        }
    }

    #[test]
    fn small_config_radius_uses_small_dwm_corners() {
        assert_eq!(dwm_corner_radius(4.0), 4.0);
        assert_eq!(dwm_corner_radius(8.0), 8.0);
        assert_eq!(dwm_corner_radius(16.0), 8.0);
    }
}
