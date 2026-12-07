//! Is a full-screen app (game, video, browser in F11) in front on the
//! island's monitor? Then the island gets out of the way.
//!
//! Island hears about full-screen changes the same way the taskbar does: it
//! registers as an app bar and Windows sends ABN_FULLSCREENAPP. That covers
//! F11 too, which changes a window's size without changing focus.

use crate::placement::Rect;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_STYLE, GetClassNameW, GetForegroundWindow, GetWindowLongW, GetWindowRect, WS_CAPTION,
};

/// Desktop and taskbar windows can span the monitor without being "apps".
const SHELL_CLASSES: [&str; 4] = ["Progman", "WorkerW", "Shell_TrayWnd", "Shell_SecondaryTrayWnd"];

/// Covers the whole monitor and has no title bar. (Maximized windows have a
/// title bar and don't cover the taskbar, so they don't count.)
pub fn is_fullscreen(window: Rect, monitor: Rect, has_caption: bool) -> bool {
    let covers = window.left <= monitor.left
        && window.top <= monitor.top
        && window.right >= monitor.right
        && window.bottom >= monitor.bottom;
    covers && !has_caption
}

/// Whether the foreground window is full-screen on `monitor`.
pub fn foreground_fullscreen_on(monitor: HMONITOR, own: HWND) -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_invalid() || fg == own {
            return false;
        }
        let mut class = [0u16; 64];
        let len = GetClassNameW(fg, &mut class) as usize;
        let class = String::from_utf16_lossy(&class[..len]);
        if SHELL_CLASSES.contains(&class.as_str()) {
            return false;
        }
        if MonitorFromWindow(fg, MONITOR_DEFAULTTONULL) != monitor {
            return false;
        }
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let mut r = RECT::default();
        if !GetMonitorInfoW(monitor, &mut info).as_bool() || GetWindowRect(fg, &mut r).is_err() {
            return false;
        }
        let rect = |r: RECT| Rect { left: r.left, top: r.top, right: r.right, bottom: r.bottom };
        let style = GetWindowLongW(fg, GWL_STYLE) as u32;
        is_fullscreen(rect(r), rect(info.rcMonitor), style & WS_CAPTION.0 == WS_CAPTION.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MONITOR: Rect = Rect { left: 0, top: 0, right: 3840, bottom: 2160 };

    #[test]
    fn borderless_window_covering_the_monitor_is_fullscreen() {
        assert!(is_fullscreen(MONITOR, MONITOR, false));
        // Some games overshoot the monitor by a few pixels.
        assert!(is_fullscreen(Rect { left: -2, top: -2, right: 3842, bottom: 2162 }, MONITOR, false));
    }

    #[test]
    fn maximized_and_smaller_windows_are_not() {
        // Maximized: has a title bar (and its invisible borders overshoot).
        assert!(!is_fullscreen(Rect { left: -8, top: -8, right: 3848, bottom: 2072 }, MONITOR, true));
        // Borderless but not covering the taskbar area.
        assert!(!is_fullscreen(Rect { left: 0, top: 0, right: 3840, bottom: 2064 }, MONITOR, false));
    }
}
