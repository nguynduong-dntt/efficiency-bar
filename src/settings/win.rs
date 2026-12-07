//! The Settings window: a normal Windows window (title bar, close button,
//! taskbar entry) whose content Island draws itself, with the same renderer
//! and text engine as the island.

use super::{Cmd, Drag, Layout, View};
use crate::config::Config;
use crate::render::{self, IslandRect};
use crate::theme::color::Rgba;
use crate::theme::{ThemeKind, system};
use crate::window as island;
use std::cell::RefCell;
use std::ffi::c_void;
use tiny_skia::Pixmap;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DWMWINDOWATTRIBUTE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Variant::VT_LPWSTR;
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::Shell::SHStrDupW;
use windows::core::{PCWSTR, w};

const DWMWA_USE_IMMERSIVE_DARK_MODE: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(20);
const STYLE: WINDOW_STYLE = WINDOW_STYLE(WS_OVERLAPPED.0 | WS_CAPTION.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0);

struct State {
    hwnd: HWND,
    hsv: (f32, f32, f32),
    alpha: u8,
    hex: String,
    hex_focus: bool,
    /// Dragging in the picker, and the settings from before the drag (so the
    /// final color is saved once, when you let go).
    drag: Option<(Drag, Config)>,
    /// The last layout drawn, for hit-testing.
    layout: Option<Layout>,
}

thread_local! {
    static SETTINGS: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    SETTINGS.with(|cell| cell.try_borrow_mut().ok()?.as_mut().map(f))
}

fn picker_from(color: Rgba) -> ((f32, f32, f32), u8, String) {
    (color.to_hsv(), color.a, color.to_hex())
}

/// Open the window (or bring it to the front if it's already open).
pub fn open() {
    if let Some(hwnd) = with(|s| s.hwnd) {
        unsafe {
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
        }
        return;
    }
    let Some(cfg) = island::current_config() else { return };
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else { return };
        let instance: HINSTANCE = module.into();
        let class = w!("IslandSettings");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hIcon: LoadIconW(Some(instance), APP_ICON).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&wc); // fails harmlessly if already registered
        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            w!("Efficiency Bar settings"),
            STYLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            100,
            100,
            None,
            None,
            Some(instance),
            None,
        ) else {
            return;
        };
        let (hsv, alpha, hex) = picker_from(cfg.color);
        SETTINGS.with(|cell| {
            *cell.borrow_mut() =
                Some(State { hwnd, hsv, alpha, hex, hex_focus: false, drag: None, layout: None });
        });
        size_and_center(hwnd);
        set_title_bar(hwnd);
        use_own_taskbar_icon(hwnd, instance);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}

/// The app icon: resource 1 in packaging/app.rc.
const APP_ICON: PCWSTR = PCWSTR(1 as *const u16);

/// Show the app icon on the window's taskbar button. Under the package
/// identity the taskbar would look up the package logo instead, which Windows
/// can't load for this sparse package (a blank tile). A window-level app id
/// makes the taskbar use the window's own icons. Must run before it's shown.
unsafe fn use_own_taskbar_icon(hwnd: HWND, instance: HINSTANCE) {
    unsafe {
        for (kind, metric) in [(ICON_BIG, SM_CXICON), (ICON_SMALL, SM_CXSMICON)] {
            let size = GetSystemMetrics(metric);
            if let Ok(icon) = LoadImageW(Some(instance), APP_ICON, IMAGE_ICON, size, size, LR_DEFAULTCOLOR) {
                SendMessageW(hwnd, WM_SETICON, Some(WPARAM(kind as usize)), Some(LPARAM(icon.0 as isize)));
            }
        }
        let Ok(store) = SHGetPropertyStoreForWindow::<IPropertyStore>(hwnd) else { return };
        // PROPVARIANT frees its string when dropped, so it must own a COM copy.
        let Ok(id) = SHStrDupW(w!("EfficiencyBar.Settings")) else { return };
        let mut value = PROPVARIANT::default();
        (*value.Anonymous.Anonymous).vt = VT_LPWSTR;
        (*value.Anonymous.Anonymous).Anonymous.pwszVal = id;
        if let Err(e) = store.SetValue(&PKEY_AppUserModel_ID, &value) {
            crate::diag::log(&format!("settings: own taskbar icon unavailable: {e}"));
        }
    }
}

/// Close it (when Island quits).
pub fn close() {
    if let Some(hwnd) = with(|s| s.hwnd) {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}

/// Settings changed elsewhere (menu, hotkey, config file): redraw, and
/// follow the new accent color unless you're editing it right now.
pub fn refresh() {
    let Some(cfg) = island::current_config() else { return };
    let hwnd = with(|s| {
        if s.drag.is_none() && !s.hex_focus {
            let (hsv, alpha, hex) = picker_from(cfg.color);
            // Keep the hue when the color has none (grays), so the square doesn't jump.
            s.hsv = if hsv.1 == 0.0 { (s.hsv.0, hsv.1, hsv.2) } else { hsv };
            s.alpha = alpha;
            s.hex = hex;
        }
        s.hwnd
    });
    if let Some(hwnd) = hwnd {
        set_title_bar(hwnd);
        invalidate(hwnd);
    }
}

fn invalidate(hwnd: HWND) {
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

fn dpi_of(hwnd: HWND) -> u32 {
    unsafe { GetDpiForWindow(hwnd) }.max(96)
}

/// Size the window to fit the content at its DPI, centered on its monitor.
fn size_and_center(hwnd: HWND) {
    unsafe {
        let dpi = dpi_of(hwnd);
        let s = dpi as f32 / 96.0;
        let mut r = RECT { left: 0, top: 0, right: (super::W * s).round() as i32, bottom: (super::H * s).round() as i32 };
        let _ = AdjustWindowRectExForDpi(&mut r, STYLE, false, WINDOW_EX_STYLE(0), dpi);
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(monitor, &mut info);
        let work = info.rcWork;
        let x = work.left + ((work.right - work.left) - w) / 2;
        let y = work.top + ((work.bottom - work.top) - h) / 2;
        let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

/// A dark title bar in dark mode, like other Windows 11 apps.
fn set_title_bar(hwnd: HWND) {
    let dark: u32 = system::dark_mode() as u32;
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const u32 as *const c_void, 4);
    }
}

/// Everything the page shows right now.
fn view() -> Option<View> {
    let cfg = island::current_config()?;
    let (hsv, alpha, hex, hex_focus) = with(|s| (s.hsv, s.alpha, s.hex.clone(), s.hex_focus))?;
    Some(View {
        cfg,
        autostart: crate::autostart::enabled(),
        hsv,
        alpha,
        hex,
        hex_focus,
        dark: system::dark_mode(),
        accent: system::accent(),
    })
}

fn paint(hwnd: HWND) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        let mut client = RECT::default();
        let _ = GetClientRect(hwnd, &mut client);
        let (w, h) = (client.right.max(1), client.bottom.max(1));
        let s = dpi_of(hwnd) as f32 / 96.0;
        if let (Some(v), Some(mut pm)) = (view(), Pixmap::new(w as u32, h as u32)) {
            let layout = super::layout(&v);
            let bg = super::background(v.dark);
            pm.fill(tiny_skia::Color::from_rgba8(bg.r, bg.g, bg.b, 255));
            let whole = IslandRect { x: 0.0, y: 0.0, w: w as f32, h: h as f32 };
            island::with_text(|text| render::draw_content(&mut pm, None, text, &layout.els, whole, s, 1.0));
            let mut bgra = vec![0u8; (w * h * 4) as usize];
            render::to_bgra(&pm, &mut bgra);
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
            SetDIBitsToDevice(hdc, 0, 0, w as u32, h as u32, 0, 0, 0, h as u32, bgra.as_ptr() as *const c_void, &bmi, DIB_RGB_COLORS);
            with(|st| st.layout = Some(layout));
        }
        let _ = EndPaint(hwnd, &ps);
    }
}

/// Mouse position in DIPs.
fn dip_point(hwnd: HWND, lparam: LPARAM) -> (f32, f32) {
    let s = dpi_of(hwnd) as f32 / 96.0;
    let x = (lparam.0 & 0xFFFF) as i16 as f32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
    (x / s, y / s)
}

/// The picker moved: preview the color live (saved when the drag ends).
fn drag_to(hwnd: HWND, x: f32, y: f32) {
    let color = with(|s| {
        let (target, _) = s.drag.as_ref()?;
        let layout = s.layout.as_ref()?;
        let (hsv, alpha) = super::pick(layout, *target, x, y, s.hsv, s.alpha);
        s.hsv = hsv;
        s.alpha = alpha;
        let c = Rgba::from_hsv(hsv.0, hsv.1, hsv.2).with_alpha(alpha);
        s.hex = c.to_hex();
        Some(c)
    })
    .flatten();
    if let Some(c) = color {
        island::preview_color(c);
        invalidate(hwnd);
    }
}

/// Use an accent color: switch to the Accent theme and save.
fn set_color(color: Rgba) {
    island::change_config(|c| {
        c.color = color;
        c.theme = ThemeKind::Accent;
    });
    let (hsv, alpha, hex) = picker_from(color);
    with(|s| {
        s.hsv = hsv;
        s.alpha = alpha;
        s.hex = hex;
        s.hex_focus = false;
    });
}

fn run(hwnd: HWND, cmd: Cmd) {
    if cmd != Cmd::FocusHex {
        with(|s| s.hex_focus = false);
    }
    match cmd {
        Cmd::Theme(t) => island::change_config(|c| c.theme = t),
        Cmd::Mode(m) => island::change_config(|c| c.mode = m),
        Cmd::BlurOpacity(p) => island::change_config(|c| c.blur_opacity = p),
        Cmd::Corner(r) => island::change_config(|c| c.corner_radius = r as f32),
        Cmd::ToggleBorder => island::change_config(|c| c.border = !c.border),
        // Picking a position undocks; picking a taskbar spot docks.
        Cmd::Anchor(a) => island::change_config(|c| {
            c.anchor = a;
            c.taskbar = false;
        }),
        Cmd::ToggleDock => island::change_config(|c| c.taskbar = !c.taskbar),
        Cmd::Slot(slot) => island::change_config(|c| {
            c.taskbar_slot = slot;
            c.taskbar = true;
        }),
        Cmd::Monitor(m) => island::change_config(|c| c.monitor = m),
        Cmd::ToggleClock => island::change_config(|c| c.show_clock = !c.show_clock),
        Cmd::ToggleFullscreen => island::change_config(|c| c.hide_in_fullscreen = !c.hide_in_fullscreen),
        Cmd::ToggleAutostart => crate::autostart::set(!crate::autostart::enabled()),
        Cmd::Preset(p) => {
            let alpha = with(|s| s.alpha).unwrap_or(255);
            set_color(p.with_alpha(alpha));
        }
        Cmd::WindowsAccent => set_color(system::accent()),
        Cmd::FocusHex => {
            with(|s| s.hex_focus = true);
        }
        Cmd::OpenFile => island::open_config_file(),
    }
    invalidate(hwnd);
}

fn click(hwnd: HWND, x: f32, y: f32) {
    // Start dragging in the picker?
    let started = with(|s| {
        let layout = s.layout.as_ref()?;
        let target = super::drag_target(layout, x, y)?;
        let before = island::current_config()?;
        s.drag = Some((target, before));
        s.hex_focus = false;
        Some(())
    })
    .flatten();
    if started.is_some() {
        unsafe {
            SetCapture(hwnd);
        }
        drag_to(hwnd, x, y);
        return;
    }
    let cmd = with(|s| s.layout.as_ref().and_then(|l| crate::ui::hit(&l.els, x, y))).flatten();
    match cmd {
        Some(crate::island::state::Action::Setting(c)) => run(hwnd, c),
        _ => {
            with(|s| s.hex_focus = false);
            invalidate(hwnd);
        }
    }
}

fn end_drag() {
    let Some((_, before)) = with(|s| s.drag.take()).flatten() else { return };
    unsafe {
        let _ = ReleaseCapture();
    }
    if let Some(now) = island::current_config() {
        island::commit_config(&before, now);
    }
}

/// A character typed while the HEX field has focus.
fn type_char(hwnd: HWND, ch: char) {
    let Some((focus, hex)) = with(|s| (s.hex_focus, s.hex.clone())) else { return };
    if !focus {
        return;
    }
    match ch {
        '\r' => match Rgba::parse(&hex) {
            Ok(c) => set_color(c),
            Err(_) => crate::diag::log(&format!("not a color: {hex:?} (use #RRGGBB or #RRGGBBAA)")),
        },
        '\u{1b}' => {
            // Esc: put back the current color.
            if let Some(cfg) = island::current_config() {
                let (hsv, alpha, hex) = picker_from(cfg.color);
                with(|s| {
                    s.hsv = hsv;
                    s.alpha = alpha;
                    s.hex = hex;
                    s.hex_focus = false;
                });
            }
        }
        c => {
            with(|s| s.hex = super::type_hex(&s.hex, c));
        }
    }
    invalidate(hwnd);
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            paint(hwnd);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_LBUTTONDOWN => {
            let (x, y) = dip_point(hwnd, lparam);
            click(hwnd, x, y);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if with(|s| s.drag.is_some()) == Some(true) {
                let (x, y) = dip_point(hwnd, lparam);
                drag_to(hwnd, x, y);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP | WM_CAPTURECHANGED => {
            end_drag();
            LRESULT(0)
        }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wparam.0 as u32) {
                type_char(hwnd, ch);
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            // Windows suggests a new size for the new DPI.
            let r = unsafe { &*(lparam.0 as *const RECT) };
            unsafe {
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            invalidate(hwnd);
            LRESULT(0)
        }
        WM_SETTINGCHANGE => {
            // Light/dark mode or accent changed.
            set_title_bar(hwnd);
            invalidate(hwnd);
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_DESTROY => {
            SETTINGS.with(|cell| *cell.borrow_mut() = None);
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
