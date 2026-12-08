//! Taskbar mode: dock the island inside the Windows taskbar.
//!
//! The compact island sits in an empty part of the taskbar (by default the
//! left corner when the taskbar icons are centered, or the center when
//! they're left-aligned) and expands upward out of it. With an auto-hiding taskbar,
//! the island docks only while the taskbar is fully shown; while it's hidden
//! the island returns to its normal `anchor` position.

use crate::placement::{Anchor, Rect};
use serde::Deserialize;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::Shell::{ABM_GETSTATE, ABS_AUTOHIDE, APPBARDATA, SHAppBarMessage};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, FindWindowW, GetWindowRect};
use windows::core::w;

/// Where along the taskbar the island docks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Slot {
    /// The left corner for centered icons (or next to the tray, if the
    /// Widgets button is using that corner); the center for left-aligned icons.
    #[default]
    Auto,
    Left,
    Center,
    Right,
}

impl Slot {
    pub const ALL: [Slot; 4] = [Slot::Auto, Slot::Left, Slot::Center, Slot::Right];

    pub fn as_str(self) -> &'static str {
        match self {
            Slot::Auto => "auto",
            Slot::Left => "left",
            Slot::Center => "center",
            Slot::Right => "right",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Slot::Auto => "Auto",
            Slot::Left => "Left",
            Slot::Center => "Center",
            Slot::Right => "Right",
        }
    }
}

/// The primary taskbar, in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskbarInfo {
    pub hwnd: HWND,
    pub rect: Rect,
    /// Left edge of the notification area (clock, tray icons), if found.
    pub tray_left: Option<i32>,
    pub left_aligned: bool,
    /// The Widgets button is shown (it sits in the left corner).
    pub widgets: bool,
}

fn rect(r: RECT) -> Rect {
    Rect { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
}

fn window_rect(hwnd: HWND) -> Option<Rect> {
    let mut r = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut r) }.ok()?;
    Some(rect(r))
}

/// Find the taskbar docked at the bottom of `monitor`: the main taskbar, or
/// a secondary monitor's own taskbar (which has no tray).
pub fn query(monitor: Rect) -> Option<TaskbarInfo> {
    let left_aligned = crate::theme::system::taskbar_left_aligned();
    let widgets = crate::theme::system::taskbar_widgets();
    unsafe {
        if let Ok(main) = FindWindowW(w!("Shell_TrayWnd"), None) {
            if let Some(tb) = window_rect(main).filter(|tb| at_bottom(*tb, monitor)) {
                let tray_left = FindWindowExW(Some(main), None, w!("TrayNotifyWnd"), None)
                    .ok()
                    .and_then(window_rect)
                    .map(|t| t.left);
                return Some(TaskbarInfo { hwnd: main, rect: tb, tray_left, left_aligned, widgets });
            }
        }
        let mut after: Option<HWND> = None;
        while let Ok(secondary) = FindWindowExW(None, after, w!("Shell_SecondaryTrayWnd"), None) {
            if let Some(tb) = window_rect(secondary).filter(|tb| at_bottom(*tb, monitor)) {
                return Some(TaskbarInfo { hwnd: secondary, rect: tb, tray_left: None, left_aligned, widgets });
            }
            after = Some(secondary);
        }
    }
    None
}

/// Whether "Automatically hide the taskbar" is on.
/// Whether a taskbar sits fully shown at the bottom of `monitor`. A cheap
/// check for polling an auto-hiding taskbar (no registry reads).
pub fn shown_at_bottom(monitor: Rect) -> bool {
    unsafe {
        let main = FindWindowW(w!("Shell_TrayWnd"), None).ok().and_then(window_rect);
        // A secondary monitor's taskbar has its own class.
        let mut found = main.filter(|tb| at_bottom(*tb, monitor));
        let mut after = None;
        while found.is_none() {
            let Ok(next) = FindWindowExW(None, after, w!("Shell_SecondaryTrayWnd"), None) else { break };
            found = window_rect(next).filter(|tb| at_bottom(*tb, monitor));
            after = Some(next);
        }
        found.is_some_and(|tb| fully_shown(tb, monitor))
    }
}

pub fn auto_hide() -> bool {
    let mut data = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, ..Default::default() };
    let state = unsafe { SHAppBarMessage(ABM_GETSTATE, &mut data) };
    state & ABS_AUTOHIDE as usize != 0
}

/// The taskbar is entirely on screen (not hidden, not mid-slide).
pub fn fully_shown(tb: Rect, monitor: Rect) -> bool {
    tb.bottom <= monitor.bottom && tb.top >= monitor.top
}

/// A horizontal bar across `monitor`, in its bottom half (including when it's
/// auto-hidden and mostly below the screen).
fn at_bottom(tb: Rect, monitor: Rect) -> bool {
    let (w, h) = (tb.right - tb.left, tb.bottom - tb.top);
    let on_monitor = tb.left >= monitor.left - 1 && tb.right <= monitor.right + 1;
    w > h && on_monitor && tb.top > (monitor.top + monitor.bottom) / 2
}

/// Which slot `Auto` means for this taskbar: the center when the icons are
/// left-aligned; otherwise the free left corner, unless the Widgets button
/// is there, in which case next to the tray.
pub fn resolve(slot: Slot, left_aligned: bool, widgets: bool) -> Slot {
    match slot {
        Slot::Auto if left_aligned => Slot::Center,
        Slot::Auto if widgets => Slot::Right,
        Slot::Auto => Slot::Left,
        s => s,
    }
}

/// Where to put a `cw`×`ch` canvas whose island rests at `island_h` pixels
/// tall inside the taskbar `tb`: returns the canvas's top-left and the
/// anchor that makes the island grow upward (and inward) from its slot.
pub fn place(slot: Slot, tb: &TaskbarInfo, cw: i32, ch: i32, island_h: i32, gap: i32) -> (i32, i32, Anchor) {
    let r = tb.rect;
    // Center the resting island vertically in the taskbar band.
    let inset = ((r.bottom - r.top - island_h) / 2).max(0);
    let y = r.bottom - inset - ch;
    match resolve(slot, tb.left_aligned, tb.widgets) {
        Slot::Left => (r.left + gap, y, Anchor::BottomLeft),
        Slot::Center => (r.left + (r.right - r.left - cw) / 2, y, Anchor::BottomCenter),
        _ => (tb.tray_left.unwrap_or(r.right) - gap - cw, y, Anchor::BottomRight),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // This PC: 3840×2160 at 200%, 96 px taskbar, tray from x = 3276.
    const MONITOR: Rect = Rect { left: 0, top: 0, right: 3840, bottom: 2160 };
    const TB: Rect = Rect { left: 0, top: 2064, right: 3840, bottom: 2160 };

    fn info(rect: Rect, left_aligned: bool, widgets: bool) -> TaskbarInfo {
        TaskbarInfo { hwnd: HWND::default(), rect, tray_left: Some(3276), left_aligned, widgets }
    }

    #[test]
    fn auto_docks_in_the_left_corner_for_centered_icons() {
        let (x, y, anchor) = place(Slot::Auto, &info(TB, false, false), 900, 400, 80, 16);
        assert_eq!((x, anchor), (16, Anchor::BottomLeft));
        // Island (80 px) centered in the 96 px band: 8 px from the bottom.
        assert_eq!(y + 400, 2160 - 8);
    }

    #[test]
    fn auto_avoids_the_widgets_button() {
        let (x, _, anchor) = place(Slot::Auto, &info(TB, false, true), 900, 400, 80, 16);
        assert_eq!(anchor, Anchor::BottomRight);
        assert_eq!(x + 900, 3276 - 16);
    }

    #[test]
    fn auto_centers_for_left_aligned_icons() {
        let (x, _, anchor) = place(Slot::Auto, &info(TB, true, false), 900, 400, 80, 16);
        assert_eq!((x, anchor), ((3840 - 900) / 2, Anchor::BottomCenter));
    }

    #[test]
    fn explicit_slots() {
        let mut tb = info(TB, false, false);
        tb.tray_left = None;
        assert_eq!(place(Slot::Left, &tb, 900, 400, 80, 16).0, 16);
        assert_eq!(place(Slot::Right, &tb, 900, 400, 80, 16).0, 3840 - 16 - 900);
    }

    #[test]
    fn follows_an_auto_hidden_taskbar_off_screen() {
        // Hidden: only 2 px peek above the screen edge.
        let hidden = Rect { left: 0, top: 2158, right: 3840, bottom: 2254 };
        assert!(at_bottom(hidden, MONITOR));
        let (_, y, _) = place(Slot::Auto, &info(hidden, false, false), 900, 400, 80, 16);
        // The resting island's top edge is below the screen.
        assert!(y + 400 - 80 >= 2160);
    }

    #[test]
    fn docks_only_while_fully_shown() {
        assert!(fully_shown(TB, MONITOR));
        // Hidden (2 px peeking) and mid-slide both count as not shown.
        assert!(!fully_shown(Rect { top: 2158, bottom: 2254, ..TB }, MONITOR));
        assert!(!fully_shown(Rect { top: 2100, bottom: 2196, ..TB }, MONITOR));
    }

    #[test]
    fn taskbar_must_be_on_this_monitor() {
        // A second 1920-wide monitor to the right of this one.
        let right = Rect { left: 3840, top: 0, right: 5760, bottom: 1080 };
        let its_taskbar = Rect { left: 3840, top: 1032, right: 5760, bottom: 1080 };
        assert!(at_bottom(its_taskbar, right));
        assert!(!at_bottom(its_taskbar, MONITOR));
        assert!(!at_bottom(TB, right));
    }

    #[test]
    fn only_bottom_taskbars() {
        assert!(at_bottom(TB, MONITOR));
        let top = Rect { left: 0, top: 0, right: 3840, bottom: 96 };
        let side = Rect { left: 0, top: 0, right: 96, bottom: 2160 };
        assert!(!at_bottom(top, MONITOR) && !at_bottom(side, MONITOR));
    }
}
