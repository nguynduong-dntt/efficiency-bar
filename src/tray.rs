//! The notification-area (tray) icon and Efficiency Bar's menu, which also
//! opens on right-clicking the island itself.

use crate::config::MonitorChoice;
use crate::placement::Anchor;
use crate::theme::ThemeKind;
use crate::theme::color::Rgba;
use std::ffi::c_void;
use tiny_skia::{FillRule, Paint, Pixmap, Transform};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS, DeleteObject,
};
use windows::Win32::UI::Shell::{NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::core::PCWSTR;

const TRAY_ID: u32 = 1;

pub struct Tray {
    hwnd: HWND,
    icon: HICON,
}

/// Fallback when the exe has no icon resource (built without the Windows SDK):
/// a rounded pill with an orange dot, light on a dark taskbar, dark on light.
fn draw_icon(size: u32, dark_taskbar: bool) -> Option<Pixmap> {
    let mut pm = Pixmap::new(size, size)?;
    let s = size as f32;
    let (w, h) = (s * 0.92, s * 0.42);
    let (x, y) = ((s - w) / 2.0, (s - h) / 2.0);
    let mut paint = Paint::default();
    paint.anti_alias = true;
    let body = if dark_taskbar { Rgba::rgb(240, 240, 240) } else { Rgba::rgb(26, 26, 26) };
    paint.set_color_rgba8(body.r, body.g, body.b, 255);
    let pill = crate::render::rounded_rect(x, y, w, h, h * 0.42)?;
    pm.fill_path(&pill, &paint, FillRule::Winding, Transform::identity(), None);
    paint.set_color_rgba8(255, 159, 10, 255);
    let d = h * 0.48;
    let dot = tiny_skia::PathBuilder::from_circle(x + w - h * 0.5, s / 2.0, d / 2.0)?;
    pm.fill_path(&dot, &paint, FillRule::Winding, Transform::identity(), None);
    Some(pm)
}

/// Turn a pixmap into an HICON (icons use straight, not premultiplied, alpha).
fn make_icon(pm: &Pixmap) -> Option<HICON> {
    let (w, h) = (pm.width() as i32, pm.height() as i32);
    unsafe {
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let color = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        let dst = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
        for (d, p) in dst.chunks_exact_mut(4).zip(pm.pixels()) {
            let c = p.demultiply();
            d.copy_from_slice(&[c.blue(), c.green(), c.red(), c.alpha()]);
        }
        let mask = CreateBitmap(w, h, 1, 1, None);
        let info = ICONINFO { fIcon: true.into(), xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
        let icon = CreateIconIndirect(&info).ok();
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}

/// Resource id of the tray icon in packaging/app.rc.
const TRAY_ICON_ID: u16 = 2;

fn icon_for(dark_taskbar: bool) -> Option<HICON> {
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16);
    let embedded = unsafe {
        let module = GetModuleHandleW(None).ok()?;
        LoadImageW(Some(module.into()), PCWSTR(TRAY_ICON_ID as usize as *const u16), IMAGE_ICON, size, size, LR_DEFAULTCOLOR)
    };
    match embedded {
        Ok(handle) => Some(HICON(handle.0)),
        Err(_) => make_icon(&draw_icon(size as u32, dark_taskbar)?),
    }
}

fn notify_data(hwnd: HWND, message: u32, icon: HICON) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ID,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: message,
        hIcon: icon,
        ..Default::default()
    };
    for (d, s) in nid.szTip.iter_mut().zip(crate::APP_NAME.encode_utf16()) {
        *d = s;
    }
    nid
}

impl Tray {
    /// Add the tray icon; clicks arrive at `hwnd` as `message`.
    pub fn add(hwnd: HWND, message: u32, dark_taskbar: bool) -> Option<Tray> {
        let icon = icon_for(dark_taskbar)?;
        let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &notify_data(hwnd, message, icon)) }.as_bool();
        if !ok {
            unsafe {
                let _ = DestroyIcon(icon);
            }
            return None;
        }
        Some(Tray { hwnd, icon })
    }

    /// Redraw for a light/dark taskbar change.
    pub fn restyle(&mut self, message: u32, dark_taskbar: bool) {
        if let Some(icon) = icon_for(dark_taskbar) {
            unsafe {
                let _ = Shell_NotifyIconW(NIM_MODIFY, &notify_data(self.hwnd, message, icon));
                let _ = DestroyIcon(self.icon);
            }
            self.icon = icon;
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            let nid = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: self.hwnd, uID: TRAY_ID, ..Default::default() };
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            let _ = DestroyIcon(self.icon);
        }
    }
}

/// Current settings, for checkmarks.
pub struct MenuState {
    pub theme: ThemeKind,
    pub anchor: Anchor,
    pub docked: bool,
    pub monitor: MonitorChoice,
    pub hide_in_fullscreen: bool,
    pub autostart: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Theme(ThemeKind),
    Anchor(Anchor),
    ToggleTaskbar,
    Monitor(MonitorChoice),
    ToggleFullscreenHide,
    ToggleAutostart,
    OpenConfig,
    OpenSettings,
    Quit,
}

const ID_SETTINGS: usize = 90;
const THEME_BASE: usize = 100;
const ANCHOR_BASE: usize = 200;
const ID_TASKBAR: usize = 300;
const MONITOR_BASE: usize = 310;
const ID_FULLSCREEN: usize = 320;
const ID_AUTOSTART: usize = 330;
const ID_CONFIG: usize = 340;
const ID_QUIT: usize = 399;
const MONITORS: [MonitorChoice; 2] = [MonitorChoice::Primary, MonitorChoice::Active];

fn decode(id: usize) -> Option<Command> {
    match id {
        ID_TASKBAR => Some(Command::ToggleTaskbar),
        ID_FULLSCREEN => Some(Command::ToggleFullscreenHide),
        ID_AUTOSTART => Some(Command::ToggleAutostart),
        ID_CONFIG => Some(Command::OpenConfig),
        ID_SETTINGS => Some(Command::OpenSettings),
        ID_QUIT => Some(Command::Quit),
        _ if (THEME_BASE..THEME_BASE + ThemeKind::ALL.len()).contains(&id) => {
            Some(Command::Theme(ThemeKind::ALL[id - THEME_BASE]))
        }
        _ if (ANCHOR_BASE..ANCHOR_BASE + Anchor::ALL.len()).contains(&id) => {
            Some(Command::Anchor(Anchor::ALL[id - ANCHOR_BASE]))
        }
        _ if (MONITOR_BASE..MONITOR_BASE + MONITORS.len()).contains(&id) => Some(Command::Monitor(MONITORS[id - MONITOR_BASE])),
        _ => None,
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn item(menu: HMENU, id: usize, label: &str, checked: bool) {
    let text = wide(label);
    let flags = if checked { MF_STRING | MF_CHECKED } else { MF_STRING };
    unsafe {
        let _ = AppendMenuW(menu, flags, id, PCWSTR(text.as_ptr()));
    }
}

/// A submenu of radio items; `current` is the index to check.
unsafe fn radio_submenu(parent: HMENU, label: &str, base: usize, labels: &[&str], current: usize) {
    unsafe {
        let Ok(sub) = CreatePopupMenu() else { return };
        for (i, l) in labels.iter().enumerate() {
            item(sub, base + i, l, false);
        }
        let last = (base + labels.len() - 1) as u32;
        let _ = CheckMenuRadioItem(sub, base as u32, last, (base + current) as u32, MF_BYCOMMAND.0);
        let text = wide(label);
        let _ = AppendMenuW(parent, MF_POPUP, sub.0 as usize, PCWSTR(text.as_ptr()));
    }
}

/// Show the menu at the cursor and return what was picked.
pub fn show_menu(hwnd: HWND, state: &MenuState) -> Option<Command> {
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        item(menu, ID_SETTINGS, "Settings…", false);
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let themes: Vec<&str> = ThemeKind::ALL.iter().map(|t| t.label()).collect();
        let theme_i = ThemeKind::ALL.iter().position(|t| *t == state.theme).unwrap_or(0);
        radio_submenu(menu, "Theme", THEME_BASE, &themes, theme_i);
        let anchors: Vec<&str> = Anchor::ALL.iter().map(|a| a.label()).collect();
        let anchor_i = Anchor::ALL.iter().position(|a| *a == state.anchor).unwrap_or(0);
        radio_submenu(menu, "Position", ANCHOR_BASE, &anchors, anchor_i);
        let monitor_i = MONITORS.iter().position(|m| *m == state.monitor).unwrap_or(0);
        radio_submenu(menu, "Monitor", MONITOR_BASE, &["Primary", "Follow the active window"], monitor_i);
        item(menu, ID_TASKBAR, "Dock in taskbar\tCtrl+Alt+B", state.docked);
        item(menu, ID_FULLSCREEN, "Hide in full-screen apps", state.hide_in_fullscreen);
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        item(menu, ID_AUTOSTART, "Start with Windows", state.autostart);
        item(menu, ID_CONFIG, "Open settings file", false);
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        item(menu, ID_QUIT, &format!("Quit {}", crate::APP_NAME), false);

        // Required so the menu closes when you click elsewhere.
        let _ = SetForegroundWindow(hwnd);
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        let picked = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, at.x, at.y, None, hwnd, None);
        let _ = PostMessageW(Some(hwnd), WM_NULL, Default::default(), Default::default());
        let _ = DestroyMenu(menu);
        decode(picked.0 as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_ids_round_trip() {
        for (i, t) in ThemeKind::ALL.iter().enumerate() {
            assert_eq!(decode(THEME_BASE + i), Some(Command::Theme(*t)));
        }
        for (i, a) in Anchor::ALL.iter().enumerate() {
            assert_eq!(decode(ANCHOR_BASE + i), Some(Command::Anchor(*a)));
        }
        assert_eq!(decode(MONITOR_BASE + 1), Some(Command::Monitor(MonitorChoice::Active)));
        assert_eq!(decode(ID_QUIT), Some(Command::Quit));
        // Cancelled menu (0) and gaps decode to nothing.
        assert_eq!(decode(0), None);
        assert_eq!(decode(THEME_BASE + ThemeKind::ALL.len()), None);
    }

    #[test]
    fn icon_draws_with_transparent_corners() {
        let pm = draw_icon(32, true).unwrap();
        assert_eq!(pm.pixel(0, 0).unwrap().alpha(), 0);
        assert_eq!(pm.pixel(10, 16).unwrap().alpha(), 255);
    }
}
