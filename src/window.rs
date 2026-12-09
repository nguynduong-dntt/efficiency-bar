//! The Win32 overlay window: a layered, topmost, non-activating popup whose
//! pixels (including per-pixel alpha) come from `UpdateLayeredWindow`.
//!
//! The window is a fixed-size transparent canvas, big enough for the expanded
//! island plus spring overshoot. The island is drawn inside it, hugging the
//! anchored edges. Transparent pixels are click-through, so only the island
//! itself takes the mouse. While a spring is moving, the loop renders one frame
//! per display refresh (`DwmFlush`). Once it settles, the loop sleeps in
//! `GetMessageW`, using no CPU.

use crate::anim::shape::{self, IslandShape, Mode};
use crate::anim::spring::Spring;
use crate::backdrop::{self, Backdrop};
use crate::config::{self, Config, MonitorChoice};
use crate::tray::{self, Command, MenuState, Tray};
use crate::theme::color::Rgba;
use crate::{autostart, clock, diag, fullscreen, open, settings, watch};
use crate::alarms;
use crate::island::state::{Action, Effect, Event, Hud, Island, View};
use crate::placement::{self, Anchor, Rect};
use crate::render::{self, IslandRect, PxRect};
use crate::sources::media::{self, MediaHandle, MediaInfo};
use crate::sources::notifications::{self, Notice};
use crate::sources::power::{self, PowerState};
use crate::sources::volume;
use crate::text::TextRenderer;
use crate::theme::adaptive::Wallpaper;
use crate::theme::{self, Palette, ThemeKind, system};
use crate::ui::{self, El};
use std::cell::RefCell;
use crate::taskbar;
use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::sync::mpsc::Receiver;
use std::time::Instant;
use tiny_skia::{Mask, Pixmap};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Diagnostics::Debug::MessageBeep;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{ABM_NEW, ABM_REMOVE, APPBARDATA, SHAppBarMessage, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Error, HSTRING, Result, w};

/// Ctrl+Alt+P: cycle the six screen positions.
const HOTKEY_ANCHOR: i32 = 2;
/// Ctrl+Alt+T: cycle themes.
const HOTKEY_THEME: i32 = 3;
/// Ctrl+Alt+B: toggle docking in the taskbar.
const HOTKEY_TASKBAR: i32 = 4;

/// Taskbar mode: island height = taskbar height minus this (DIPs), and the
/// gap kept from the tray or taskbar edge.
const TASKBAR_INSET: f32 = 8.0;
const TASKBAR_GAP: f32 = 8.0;

/// Startup animation, in seconds from launch: the dot pops in, stretches
/// sideways at STRETCH_AT, its round ends ease into the island's corners from
/// ROUND_AT over ROUND_FOR, then the content fades in and it's done.
const INTRO_STRETCH_AT: f32 = 0.35;
const INTRO_ROUND_AT: f32 = 0.75;
const INTRO_ROUND_FOR: f32 = 0.35;
const INTRO_END: f32 = INTRO_ROUND_AT + INTRO_ROUND_FOR;

/// Gliding between positions (docking, undocking, changing position): a
/// soft spring with almost no overshoot.
const SLIDE_STIFFNESS: f32 = 140.0;
const SLIDE_RATIO: f32 = 0.92;

/// Updates the resting island's time (and checks alarms) when the minute changes.
const CLOCK_TIMER: usize = 5;
/// A ringing alarm beeps this often.
const ALARM_BEEP_EVERY: std::time::Duration = std::time::Duration::from_secs(2);
const WM_TIMECHANGE_MSG: u32 = 0x001E;
const PBT_APMRESUMEAUTOMATIC: usize = 0x0012;

/// Re-check our z-order shortly after a foreground change.
const ZORDER_TIMER: usize = 3;
const ZORDER_RECHECK_MS: u32 = 150;

/// With an auto-hiding taskbar, check whether it's shown this often.
const DOCK_POLL_TIMER: usize = 4;
const DOCK_POLL_MS: u32 = 100;

/// The taskbar we're docked to (for filtering its move events).
static TASKBAR_HWND: AtomicIsize = AtomicIsize::new(0);
/// Explorer broadcasts this when the taskbar is (re)created, e.g. after a restart.
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

// Not exported by the `windows` crate's WindowsAndMessaging module. Without
// these, a `match` arm would silently bind a catch-all variable instead.
const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_DWMCOLORIZATIONCOLORCHANGED: u32 = 0x0320;

/// Collapse an expanded island this long after the cursor leaves it.
const COLLAPSE_TIMER: usize = 1;
const COLLAPSE_AFTER_MS: u32 = 2500;

/// Refresh live content while an activity is running: smoothly (~30 fps)
/// for the music waveform and progress bar, a few times a second otherwise.
const TICK_TIMER: usize = 2;
const TICK_MS: u32 = 250;
const ANIMATE_MS: u32 = 33;

/// Posted by the media worker when new now-playing state is queued.
const WM_APP_MEDIA: u32 = WM_APP + 1;
/// Posted by the Core Audio callback on every master volume/mute change.
const WM_APP_VOLUME: u32 = WM_APP + 2;
/// Posted by the notification worker when a new notification is queued.
const WM_APP_NOTICE: u32 = WM_APP + 3;
/// Clicks on the tray icon.
const WM_APP_TRAY: u32 = WM_APP + 4;
/// The config file was saved.
const WM_APP_CONFIG: u32 = WM_APP + 5;
/// App-bar notifications from the shell (full-screen apps, auto-hide changes).
const WM_APP_APPBAR: u32 = WM_APP + 6;
const ABN_STATECHANGE: u32 = 0;
const ABN_FULLSCREENAPP: u32 = 2;
/// Debug builds only: show a battery HUD without a battery.
/// WPARAM = percent, LPARAM bit 0 = charging, bit 1 = low.
#[cfg(debug_assertions)]
const WM_APP_DEBUG_BATTERY: u32 = WM_APP + 9;
/// Debug builds only: show a sample notification (WPARAM picks which).
#[cfg(debug_assertions)]
const WM_APP_DEBUG_NOTICE: u32 = WM_APP + 10;

const PBT_APMPOWERSTATUSCHANGE: usize = 0x000A;

/// Content crossfade when the view changes, in seconds: the old content fades
/// out quickly while the shape starts moving, the new content fades in as the
/// shape arrives.
const FADE_OUT: f32 = 0.12;
const FADE_IN_START: f32 = 0.10;
const FADE_IN: f32 = 0.22;
const FADE_TOTAL: f32 = FADE_IN_START + FADE_IN;

/// The window canvas on screen, in physical pixels.
#[derive(Debug, Clone, Copy)]
struct Layout {
    /// The whole monitor (for mapping the wallpaper).
    monitor: Rect,
    dpi: u32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    /// Which edges the island hugs inside the canvas (the configured anchor,
    /// or a bottom anchor when docked in the taskbar).
    anchor: Anchor,
    /// Resting island size in DIPs (shorter in the taskbar, to fit its band).
    base: (f32, f32),
    /// Docked in the taskbar right now.
    docked: bool,
    /// The monitor (HMONITOR) the island is on.
    hmon: isize,
}

/// A 32-bit top-down DIB selected into a memory DC, reused across frames.
struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    w: i32,
    h: i32,
}

impl Surface {
    fn new(w: i32, h: i32) -> Result<Surface> {
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return Err(Error::from_win32());
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h, // negative = top-down rows, matching tiny-skia
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let bitmap = match CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
                Ok(b) => b,
                Err(e) => {
                    let _ = DeleteDC(dc);
                    return Err(e);
                }
            };
            let old = SelectObject(dc, bitmap.into());
            Ok(Surface { dc, bitmap, old, bits: bits as *mut u8, w, h })
        }
    }

    fn pixels(&mut self) -> &mut [u8] {
        // SAFETY: the DIB owns w*h*4 bytes for as long as `bitmap` lives.
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h * 4) as usize) }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

struct App {
    hwnd: HWND,
    /// Live settings: theme, position, docking, monitor, etc. live here and
    /// are kept in sync with the config file in both directions.
    config: Config,
    /// Live activities and expanded/collapsed state.
    island: Island,
    /// The view drawn last frame, and the one being faded out (with when).
    view: View,
    fade_from: Option<(View, Instant)>,
    /// Last frame's content and where the island was, for click hit-testing.
    content: Vec<El>,
    content_rect: Option<(IslandRect, f32)>,
    text: TextRenderer,
    /// Commands to, and updates from, the media worker thread.
    media: Option<MediaHandle>,
    media_rx: Option<Receiver<Option<MediaInfo>>>,
    /// Incoming notifications (only when running as the packaged build).
    notice_rx: Option<Receiver<Notice>>,
    /// Current tick interval (0 = stopped), to avoid re-arming needlessly.
    tick_ms: u32,
    /// Last known battery/charger state, to detect changes.
    power: Option<PowerState>,
    hovered: bool,
    shape: IslandShape,
    layout: Option<Layout>,
    pixmap: Option<Pixmap>,
    /// The canvas area the island covered last frame (None: redraw it all).
    drawn: Option<PxRect>,
    /// The clip mask for the island's current shape, kept while it holds still.
    mask: Option<(MaskKey, Option<Mask>)>,
    surface: Option<Surface>,
    /// A frame must be presented even if nothing is moving (e.g. after relayout).
    dirty: bool,
    last_tick: Option<Instant>,
    palette: Palette,
    wallpaper: Wallpaper,
    /// Acrylic window for the Blur theme (None if it couldn't be created).
    backdrop: Option<Backdrop>,
    backdrop_shown: bool,
    /// The notification-area icon (re-added if Explorer restarts).
    tray: Option<Tray>,
    /// Out of the way because a full-screen app is in front.
    hidden: bool,
    /// When the startup animation began (None once it's over).
    intro: Option<Instant>,
    /// Offset (px) gliding to zero after a move, so the island slides from
    /// where it was to where it's going instead of jumping.
    slide: (Spring, Spring),
    /// Where the island's top-left was on screen in the last frame.
    island_origin: Option<(f32, f32)>,
    /// When a ringing alarm last beeped.
    last_beep: Option<Instant>,
    /// The minute alarms were last checked for (so each rings once).
    last_alarm_minute: Option<(u8, u8)>,
    /// Polling an auto-hiding taskbar's position.
    dock_polling: bool,
    /// The next relayout follows an auto-hiding taskbar: appear at the new
    /// place instead of gliding across the screen.
    pop_next: bool,
    /// A dock/undock was put off while the island was in use.
    pending_relayout: bool,
}

/// What to do with the backdrop window after a frame is drawn.
enum BackdropOp {
    Nothing,
    Place(Backdrop, backdrop::Placement, bool),
    Hide(Backdrop),
}

impl App {
    fn busy(&self) -> bool {
        self.dirty || !self.shape.settled() || !self.slide_settled() || self.fade_from.is_some() || self.intro.is_some()
    }

    fn slide_settled(&self) -> bool {
        self.slide.0.settled() && self.slide.1.settled()
    }

    fn retarget(&mut self) {
        let (bw, bh) = self.base();
        // Startup: a dot first, as tall as the island, before it stretches.
        if self.intro.is_some_and(|t| t.elapsed().as_secs_f32() < INTRO_STRETCH_AT) {
            self.shape.set_target(bh, bh);
            return;
        }
        let mode = self.island.mode(Instant::now());
        let (w, h) = shape::size_for(mode, bw, bh, self.hovered);
        self.shape.set_target(w, h);
    }

    /// Resting island size in DIPs.
    fn base(&self) -> (f32, f32) {
        self.layout.map_or((self.config.width, self.config.height), |l| l.base)
    }
}

thread_local! {
    // Never hold this borrow across a Win32 call that can re-enter `wndproc`.
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Run `f` on the app state, if it exists and isn't already borrowed.
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|cell| {
        let mut guard = cell.try_borrow_mut().ok()?;
        guard.as_mut().map(f)
    })
}

pub fn run(config: Config) -> Result<()> {
    unsafe {
        // Physical-pixel coordinates and crisp rendering on every monitor.
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = w!("IslandOverlay");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_HAND)?,
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            return Err(Error::from_win32());
        }

        TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::Relaxed);

        // Created first so it starts below the content window.
        let backdrop = Backdrop::create(instance, config.corner_radius)
            .inspect_err(|e| eprintln!("island: blur backdrop unavailable: {e}"))
            .ok();

        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class,
            w!("Efficiency Bar"),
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

        // Starts as nothing; the startup animation grows it from a dot.
        let shape = IslandShape::new(0.0, 0.0);
        let mut island = Island::new(Instant::now());
        island.set_time_format(clock::format_hm);
        island.set_alarms(alarms::from_config(&config.alarms));
        let text = TextRenderer::new();
        let palette = theme::resolve(
            config.theme,
            &theme::Inputs {
                dark: true,
                accent: system::accent(),
                solid: config.color,
                wallpaper: None,
                border: config.border,
                blur_opacity: config.blur_opacity,
            },
        );
        APP.with(|a| {
            *a.borrow_mut() = Some(App {
                hwnd,
                tray: None,
                hidden: false,
                intro: Some(Instant::now()),
                slide: (Spring::new(0.0, SLIDE_STIFFNESS, SLIDE_RATIO), Spring::new(0.0, SLIDE_STIFFNESS, SLIDE_RATIO)),
                island_origin: None,
                dock_polling: false,
                pop_next: false,
                pending_relayout: false,
                palette,
                wallpaper: Wallpaper::default(),
                backdrop,
                backdrop_shown: false,
                config,
                island,
                last_beep: None,
                last_alarm_minute: None,
                view: View::Empty,
                fade_from: None,
                content: Vec::new(),
                content_rect: None,
                text,
                media: None,
                media_rx: None,
                notice_rx: None,
                tick_ms: 0,
                power: PowerState::read(),
                hovered: false,
                shape,
                layout: None,
                pixmap: None,
                drawn: None,
                mask: None,
                surface: None,
                dirty: true,
                last_tick: None,
            })
        });

        relayout()?;
        refresh_theme();
        update_clock(hwnd);
        frame()?;
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);

        // Tray icon and menu.
        let tray = Tray::add(hwnd, WM_APP_TRAY, system::dark_mode());
        if tray.is_none() {
            diag::log("could not add the tray icon; right-click the island for the menu");
        }
        with_app(|a| a.tray = tray);

        // Focus changes: follow the active monitor, re-assert our place above
        // the taskbar, and check for full-screen apps. (Global, so it survives
        // Explorer restarts.)
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        let _ = SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(win_event), 0, 0, flags);

        // Full-screen app notifications, the same ones the taskbar gets.
        let mut appbar = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            hWnd: hwnd,
            uCallbackMessage: WM_APP_APPBAR,
            ..Default::default()
        };
        SHAppBarMessage(ABM_NEW, &mut appbar);

        // Apply edits to the config file as soon as it's saved.
        if let Some(dir) = config::path().as_deref().and_then(|p| p.parent()) {
            watch::spawn(dir, hwnd, WM_APP_CONFIG);
        }

        // `island --settings` opens the Settings window right away.
        if std::env::args().any(|a| a == "--settings") {
            settings::open();
        }

        // Now-playing worker; it wakes us with WM_APP_MEDIA when state changes.
        let hwnd_bits = hwnd.0 as isize;
        let (handle, rx) = media::spawn(move || {
            let _ = PostMessageW(Some(HWND(hwnd_bits as *mut c_void)), WM_APP_MEDIA, WPARAM(0), LPARAM(0));
        });
        with_app(|a| {
            a.media = Some(handle);
            a.media_rx = Some(rx);
        });
        // Volume changes arrive as WM_APP_VOLUME.
        volume::spawn(hwnd, WM_APP_VOLUME);
        // Other apps' notifications arrive as WM_APP_NOTICE.
        let rx = notifications::spawn(move || {
            let _ = PostMessageW(Some(HWND(hwnd_bits as *mut c_void)), WM_APP_NOTICE, WPARAM(0), LPARAM(0));
        });
        with_app(|a| a.notice_rx = Some(rx));

        for (id, key, name) in [
            (HOTKEY_ANCHOR, 'P', "Ctrl+Alt+P"),
            (HOTKEY_THEME, 'T', "Ctrl+Alt+T"),
            (HOTKEY_TASKBAR, 'B', "Ctrl+Alt+B"),
        ] {
            if let Err(e) =
                RegisterHotKey(Some(hwnd), id, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, key as u32)
            {
                eprintln!("island: could not register {name} (in use by another app?): {e}");
            }
        }

        let mut msg = MSG::default();
        loop {
            if with_app(|a| a.busy()).unwrap_or(false) {
                // Animating: drain input, render, then wait for the next vblank.
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_QUIT {
                        return Ok(());
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                report(frame());
                let _ = DwmFlush();
            } else {
                // At rest: sleep until something happens.
                if !GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    return Ok(());
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

/// The monitor the island should be on: the primary one, or the one with the
/// window you're using (keeping the current one while nothing else is focused).
fn target_monitor(choice: MonitorChoice, own: HWND, current: Option<isize>) -> HMONITOR {
    unsafe {
        let primary = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        if choice == MonitorChoice::Primary {
            return primary;
        }
        let fg = GetForegroundWindow();
        if fg.is_invalid() || fg == own {
            return current.map_or(primary, |m| HMONITOR(m as *mut c_void));
        }
        MonitorFromWindow(fg, MONITOR_DEFAULTTOPRIMARY)
    }
}

/// Full rect, work area and DPI of a monitor.
fn monitor_info(monitor: HMONITOR) -> Result<(Rect, Rect, u32)> {
    unsafe {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return Err(Error::from_win32());
        }
        let (mut dpi, mut dpi_y) = (96u32, 96u32);
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y)?;
        let rect = |r: RECT| Rect { left: r.left, top: r.top, right: r.right, bottom: r.bottom };
        Ok((rect(info.rcMonitor), rect(info.rcWork), dpi))
    }
}

/// Re-read dark mode, accent and wallpaper, and resolve the theme's colors.
fn refresh_theme() {
    let dark = system::dark_mode();
    let accent = system::accent();
    let result = with_app(|a| {
        let wallpaper = match (a.config.theme, a.layout) {
            (ThemeKind::Adaptive, Some(l)) => {
                // Sample the area right around the resting island.
                let (w, h) = shape::size_for(Mode::Idle, l.base.0, l.base.1, false);
                let (w, h) = (placement::scale(w, l.dpi), placement::scale(h, l.dpi));
                let (ox, oy) = placement::inner_offset(l.anchor, l.w as f32, l.h as f32, w as f32, h as f32);
                let (x, y) = (l.x + ox as i32, l.y + oy as i32);
                let region = Rect { left: x, top: y, right: x + w, bottom: y + h };
                a.wallpaper.sample(l.monitor, region)
            }
            _ => None,
        };
        let inputs = theme::Inputs {
            dark: a.config.mode.is_dark(dark),
            accent,
            solid: a.config.color,
            wallpaper,
            border: a.config.border,
            blur_opacity: a.config.blur_opacity,
        };
        a.palette = theme::resolve(a.config.theme, &inputs);
        a.dirty = true;
        (a.backdrop, a.palette.backdrop)
    });
    // Apply the acrylic tint outside the borrow: it's a Win32 call.
    if let Some((Some(backdrop), Some(tint))) = result {
        if !backdrop.set_tint(tint) {
            eprintln!("island: acrylic blur isn't supported on this Windows build");
        }
    }
}

/// Recompute where the canvas sits (after DPI, display, taskbar or anchor
/// changes) and reallocate the pixel buffers if its size changed.
fn relayout() -> Result<()> {
    let Some((cfg, old, interacting, own)) =
        with_app(|a| (a.config.clone(), a.layout, a.island.expanded() || a.hovered, a.hwnd))
    else {
        return Ok(());
    };
    let (anchor, taskbar_mode) = (cfg.anchor, cfg.taskbar);
    let hmon = target_monitor(cfg.monitor, own, old.map(|l| l.hmon));
    let (monitor, work, dpi) = monitor_info(hmon)?;
    let s = dpi as f32 / 96.0;

    // Dock only while the taskbar is fully on screen. An auto-hidden taskbar
    // sends the island back to its normal `anchor` position until it returns.
    let found = if taskbar_mode { taskbar::query(monitor) } else { None };
    if taskbar_mode && found.is_none() {
        eprintln!("island: no bottom taskbar found; using the `anchor` position instead");
    }
    let dock = found.filter(|t| taskbar::fully_shown(t.rect, monitor));

    // Don't yank the island to the other end of the screen while you're
    // hovering or using it; move once you're done.
    if interacting && old.is_some_and(|l| l.docked != dock.is_some()) {
        with_app(|a| a.pending_relayout = true);
        return Ok(());
    }
    let base = match dock {
        Some(t) => (cfg.width, ((t.rect.bottom - t.rect.top) as f32 / s - TASKBAR_INSET).max(20.0)),
        None => (cfg.width, cfg.height),
    };

    let (cw_dip, ch_dip) = shape::canvas_size(base.0, base.1);
    let (cw, ch) = (placement::scale(cw_dip, dpi), placement::scale(ch_dip, dpi));
    let (x, y, anchor) = match dock {
        Some(t) => taskbar::place(
            cfg.taskbar_slot,
            &t,
            cw,
            ch,
            placement::scale(base.1, dpi),
            placement::scale(TASKBAR_GAP, dpi),
        ),
        None => {
            let (x, y) = placement::place(anchor, work, cw, ch, placement::scale(cfg.margin, dpi));
            (x, y, anchor)
        }
    };

    let resized = old.is_none_or(|l| l.w != cw || l.h != ch);
    let surface = if resized { Some(Surface::new(cw, ch)?) } else { None };

    with_app(|a| {
        // Slide from where the island is now to its new place: start the
        // move offset by the difference, which then glides to zero. Not
        // across monitors or DPI changes, where a jump is expected.
        let s = dpi as f32 / 96.0;
        let (sw, sh) = a.shape.size();
        let (iw, ih) = ((sw * s).min(cw as f32), (sh * s).min(ch as f32));
        let (ox, oy) = placement::inner_offset(anchor, cw as f32, ch as f32, iw, ih);
        let new_origin = (x as f32 + ox, y as f32 + oy);
        let same_screen = old.is_some_and(|l| l.hmon == hmon.0 as isize && l.dpi == dpi);
        let pop = std::mem::take(&mut a.pop_next);
        match (a.island_origin, same_screen && !pop) {
            (Some((px, py)), true) => {
                a.slide.0.value = px - new_origin.0;
                a.slide.1.value = py - new_origin.1;
                a.slide.0.retarget(0.0, SLIDE_RATIO);
                a.slide.1.retarget(0.0, SLIDE_RATIO);
            }
            _ => {
                a.slide.0 = Spring::new(0.0, SLIDE_STIFFNESS, SLIDE_RATIO);
                a.slide.1 = Spring::new(0.0, SLIDE_STIFFNESS, SLIDE_RATIO);
            }
        }
        a.layout = Some(Layout {
            monitor,
            dpi,
            x,
            y,
            w: cw,
            h: ch,
            anchor,
            base,
            docked: dock.is_some(),
            hmon: hmon.0 as isize,
        });
        if let Some(s) = surface {
            a.surface = Some(s);
            a.pixmap = Pixmap::new(cw as u32, ch as u32);
            a.drawn = None;
            a.mask = None;
        }
        a.pending_relayout = false;
        a.retarget();
        if pop {
            // Grow out of a dot where it now is (like at startup), which
            // reads as "moved" without a long trip across the screen.
            let dot = base.1 * 0.5;
            a.shape.start_from(dot, dot);
        }
        a.dirty = true;
    });
    if let Some(t) = found {
        TASKBAR_HWND.store(t.hwnd.0 as isize, Ordering::Relaxed);
    }
    // With an auto-hiding taskbar, poll its position: Windows doesn't
    // reliably report its slide.
    sync_dock_poll(found.is_some() && taskbar::auto_hide());
    Ok(())
}

/// Start/stop polling the taskbar's position (auto-hide only).
fn sync_dock_poll(on: bool) {
    let Some((hwnd, was)) = with_app(|a| {
        let was = a.dock_polling;
        a.dock_polling = on;
        (a.hwnd, was)
    }) else {
        return;
    };
    unsafe {
        match (on, was) {
            (true, false) => {
                SetTimer(Some(hwnd), DOCK_POLL_TIMER, DOCK_POLL_MS, None);
            }
            (false, true) => {
                let _ = KillTimer(Some(hwnd), DOCK_POLL_TIMER);
            }
            _ => {}
        }
    }
}

/// Re-dock/undock if the taskbar's visibility no longer matches the layout.
fn check_dock() {
    let Some((monitor, docked, taskbar_mode)) =
        with_app(|a| a.layout.map(|l| (l.monitor, l.docked, a.config.taskbar))).flatten()
    else {
        return;
    };
    // Only taskbar mode docks. Outside it a visible taskbar is no change:
    // treating it as one re-ran the "pop in" on every window switch.
    if taskbar_mode && taskbar::shown_at_bottom(monitor) != docked {
        // Jump with the taskbar rather than glide the length of the screen:
        // the glide lagged behind it, and stuttered on busy PCs.
        with_app(|a| a.pop_next = true);
        report(relayout());
        refresh_theme();
    }
}

/// Apply a dock change that was put off while the island was in use.
fn flush_pending_relayout() {
    if with_app(|a| a.pending_relayout && !(a.island.expanded() || a.hovered)) == Some(true) {
        report(relayout());
        refresh_theme();
    }
}

/// Foreground-window changes (delivered on our thread via the message loop).
///
/// Taskbar *movement* isn't hooked: location-change events fire for every
/// object in Explorer, the mouse cursor included, which kept the CPU busy.
/// Size changes arrive as WM_SETTINGCHANGE; auto-hide sliding is polled.
unsafe extern "system" fn win_event(
    _hook: HWINEVENTHOOK,
    event: u32,
    _hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if event != EVENT_SYSTEM_FOREGROUND {
        return;
    }
    let Some((own, choice, current, docked)) =
        with_app(|a| (a.hwnd, a.config.monitor, a.layout.map(|l| l.hmon), a.layout.is_some_and(|l| l.docked)))
    else {
        return;
    };
    // Follow the active window to another monitor.
    if choice == MonitorChoice::Active && current != Some(target_monitor(choice, own, current).0 as isize) {
        report(relayout());
        refresh_theme();
    }
    check_dock();
    update_fullscreen();
    if docked {
        // The taskbar is topmost too and comes to the front when clicked:
        // re-assert our place above it, and once more a moment later.
        reassert_topmost();
        unsafe { SetTimer(Some(own), ZORDER_TIMER, ZORDER_RECHECK_MS, None) };
    }
}

/// Hide while a full-screen app is in front on our monitor; come back after.
fn update_fullscreen() {
    let Some((own, enabled, exceptions, hmon, was_hidden, backdrop)) = with_app(|a| {
        (
            a.hwnd,
            a.config.hide_in_fullscreen,
            a.config.fullscreen_exceptions.clone(),
            a.layout.map(|l| l.hmon),
            a.hidden,
            a.backdrop.filter(|_| a.backdrop_shown),
        )
    }) else {
        return;
    };
    let hide = enabled
        && hmon.is_some_and(|m| fullscreen::foreground_fullscreen_on(HMONITOR(m as *mut c_void), own, &exceptions));
    if hide == was_hidden {
        return;
    }
    with_app(|a| {
        a.hidden = hide;
        a.dirty = true;
    });
    unsafe {
        let _ = ShowWindow(own, if hide { SW_HIDE } else { SW_SHOWNOACTIVATE });
    }
    match (hide, backdrop) {
        (true, Some(bd)) => bd.hide(),
        (false, Some(_)) => with_app(|a| a.backdrop_shown = false).unwrap_or_default(), // re-shown next frame
        _ => {}
    }
    if !hide {
        reassert_topmost();
    }
    diag::log(if hide { "full-screen app in front: hiding" } else { "full-screen app gone: showing again" });
}

/// Run a tray-menu choice (or the equivalent hotkey), saving it to the
/// config file so it sticks.
fn run_command(hwnd: HWND, command: Command) {
    match command {
        Command::Theme(t) => {
            with_app(|a| a.config.theme = t);
            config::save("theme", &config::quoted(t.as_str()));
            refresh_theme();
        }
        Command::Anchor(anchor) => {
            with_app(|a| a.config.anchor = anchor);
            config::save("anchor", &config::quoted(anchor.as_str()));
            report(relayout());
            refresh_theme();
        }
        Command::ToggleTaskbar => {
            let on = with_app(|a| {
                a.config.taskbar = !a.config.taskbar;
                a.config.taskbar
            })
            .unwrap_or(false);
            config::save("taskbar", if on { "true" } else { "false" });
            report(relayout());
            refresh_theme();
        }
        Command::Monitor(m) => {
            with_app(|a| a.config.monitor = m);
            config::save("monitor", &config::quoted(m.as_str()));
            report(relayout());
            refresh_theme();
        }
        Command::ToggleFullscreenHide => {
            let on = with_app(|a| {
                a.config.hide_in_fullscreen = !a.config.hide_in_fullscreen;
                a.config.hide_in_fullscreen
            })
            .unwrap_or(true);
            config::save("hide_in_fullscreen", if on { "true" } else { "false" });
            update_fullscreen();
        }
        Command::ToggleAutostart => autostart::set(!autostart::enabled()),
        Command::OpenConfig => open_config_file(),
        Command::OpenSettings => settings::open(),
        Command::Quit => unsafe {
            settings::close();
            let _ = DestroyWindow(hwnd);
        },
    }
    // Keep an open Settings window in step with menu and hotkey changes.
    settings::refresh();
}

fn open_menu(hwnd: HWND) {
    let Some(state) = with_app(|a| MenuState {
        theme: a.config.theme,
        anchor: a.config.anchor,
        docked: a.config.taskbar,
        monitor: a.config.monitor,
        hide_in_fullscreen: a.config.hide_in_fullscreen,
        autostart: false,
    }) else {
        return;
    };
    let state = MenuState { autostart: autostart::enabled(), ..state };
    if let Some(command) = tray::show_menu(hwnd, &state) {
        run_command(hwnd, command);
    }
}

/// The config file changed on disk: apply it (or keep the current settings
/// and log why, if it has a mistake).
fn apply_config_file() {
    match config::reload() {
        Ok(new) => apply_config(new),
        Err(e) => diag::log(&format!("{e}; keeping the current settings")),
    }
}

/// The settings now in effect.
pub fn current_config() -> Option<Config> {
    with_app(|a| a.config.clone())
}

/// Change settings (from the Settings window): apply right away and save
/// what changed to the config file.
pub fn change_config(edit: impl FnOnce(&mut Config)) {
    let Some(old) = current_config() else { return };
    let mut new = old.clone();
    edit(&mut new);
    commit_config(&old, new);
}

/// Save what differs from `old` and apply `new` (for edits that were
/// previewed first, like dragging in the color picker).
pub fn commit_config(old: &Config, new: Config) {
    config::save_changes(old, &new);
    apply_config(new);
}

/// Show an accent color live without saving (while dragging in the picker).
pub fn preview_color(color: Rgba) {
    with_app(|a| {
        a.config.color = color;
        a.config.theme = ThemeKind::Accent;
    });
    refresh_theme();
}

/// Use the island's text renderer (the Settings window draws with it too).
pub fn with_text<R>(f: impl FnOnce(&mut TextRenderer) -> R) -> Option<R> {
    with_app(|a| f(&mut a.text))
}

/// Open config.toml in Notepad.
pub fn open_config_file() {
    if let Some(path) = config::path() {
        let path = HSTRING::from(path.as_os_str());
        unsafe {
            ShellExecuteW(None, w!("open"), w!("notepad.exe"), &path, None, SW_SHOWNORMAL);
        }
    }
}

/// Apply a full set of settings: layout, theme, clock, full-screen rules.
fn apply_config(new: Config) {
    let Some((old, backdrop)) = with_app(|a| (a.config.clone(), a.backdrop)) else { return };
    if new == old {
        return; // our own save, or a no-op edit
    }
    with_app(|a| {
        a.config = new.clone();
        if new.alarms != old.alarms {
            a.island.set_alarms(alarms::from_config(&new.alarms));
        }
        a.retarget();
    });
    if new.corner_radius != old.corner_radius {
        if let Some(bd) = backdrop.filter(|bd| bd.dwm_rounds()) {
            bd.set_corners(new.corner_radius);
        }
    }
    report(relayout());
    refresh_theme();
    update_fullscreen();
    if let Some(hwnd) = with_app(|a| a.hwnd) {
        update_clock(hwnd);
    }
    settings::refresh();
    diag::log("settings applied");
}

/// Put the island back on top of the topmost band (above the taskbar), with
/// the blur backdrop directly beneath it.
fn reassert_topmost() {
    let Some((hwnd, backdrop)) = with_app(|a| (a.hwnd, a.backdrop.filter(|_| a.backdrop_shown))) else {
        return;
    };
    unsafe {
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
    }
    if let Some(bd) = backdrop {
        bd.restack(hwnd);
    }
}

/// Identifies an island shape (x, y, w, h, radius as bits) for the mask cache.
type MaskKey = [u32; 5];

/// Advance the springs, draw, and present one frame.
fn frame() -> Result<()> {
    let job = with_app(|app| {
        if app.hidden {
            // Out of the way of a full-screen app: nothing to draw.
            app.dirty = false;
            return None;
        }
        let layout = app.layout?;
        let now = Instant::now();
        let dt = app.last_tick.map_or(1.0 / 60.0, |t| (now - t).as_secs_f32());
        app.shape.step(dt);
        app.slide.0.step(dt);
        app.slide.1.step(dt);
        let settled = app.shape.settled();
        if settled {
            app.shape.snap();
        }
        if app.slide_settled() {
            app.slide.0.snap();
            app.slide.1.snap();
        }
        // Keep real frame timing while anything still moves.
        app.last_tick = if settled && app.slide_settled() && app.intro.is_none() { None } else { Some(now) };
        app.dirty = false;

        // Startup animation: once the dot has popped in, let it stretch out.
        let intro = app.intro.map(|t| (now - t).as_secs_f32());
        match intro {
            Some(e) if e >= INTRO_END => {
                app.intro = None;
                app.retarget();
            }
            Some(e) if e >= INTRO_STRETCH_AT => app.retarget(),
            _ => {}
        }

        let s = layout.dpi as f32 / 96.0;
        let (cw, ch) = (layout.w as f32, layout.h as f32);
        let (wd, hd) = app.shape.size();
        let (w, h) = ((wd * s).min(cw), (hd * s).min(ch));
        let (x, y) = placement::inner_offset(layout.anchor, cw, ch, w, h);
        // Sub-pixel while moving for smoothness; whole pixels at rest for crisp edges.
        let rect = if settled {
            IslandRect { x: x.round(), y: y.round(), w: w.round(), h: h.round() }
        } else {
            IslandRect { x, y, w, h }
        };

        // Which content to show, and crossfade when its layout changes.
        // (Nothing during the startup animation; it fades in at the end.)
        let view = if intro.is_some_and(|e| e < INTRO_END) { View::Empty } else { app.island.view(now) };
        if view.same_kind(&app.view) {
            app.view = view;
        } else {
            let old = std::mem::replace(&mut app.view, view);
            app.fade_from = Some((old, now));
        }
        let (old_view, old_alpha, new_alpha) = match &app.fade_from {
            Some((old, start)) => {
                let t = (now - *start).as_secs_f32();
                let out = (1.0 - t / FADE_OUT).max(0.0);
                let fade_in = ((t - FADE_IN_START) / FADE_IN).clamp(0.0, 1.0);
                (Some(old.clone()), out, fade_in)
            }
            None => (None, 0.0, 1.0),
        };
        if app.fade_from.as_ref().is_some_and(|(_, start)| (now - *start).as_secs_f32() >= FADE_TOTAL) {
            app.fade_from = None;
        }
        // Lay content out for the island's current size; it's clipped to the shape.
        let content = ui::layout(&app.view, wd, hd, &app.palette);

        // Corners: fully round (a dot, then a pill) during the startup
        // animation, easing into the island's own radius at the end.
        let round = hd / 2.0;
        let corner = app.config.corner_radius;
        let radius_dip = match intro {
            Some(e) if e < INTRO_ROUND_AT => round,
            Some(e) if e < INTRO_END => {
                let t = ((e - INTRO_ROUND_AT) / INTRO_ROUND_FOR).clamp(0.0, 1.0);
                let t = t * t * (3.0 - 2.0 * t); // ease in-out
                round + (corner - round) * t
            }
            _ => corner,
        };
        let radius = radius_dip * s;
        let pixmap = app.pixmap.as_mut()?;
        // Redraw only where the island is now and where it was last frame;
        // the rest of the canvas is already transparent.
        let (pw, ph) = (pixmap.width(), pixmap.height());
        let now_area = PxRect::around(rect, pw, ph);
        let area = app.drawn.map_or(PxRect::full(pw, ph), |was| was.union(now_area));
        app.drawn = Some(now_area);
        render::clear(pixmap, area);
        render::draw_island(pixmap, rect, radius, &app.palette, s);
        let key = [rect.x, rect.y, rect.w, rect.h, radius].map(f32::to_bits);
        if app.mask.as_ref().is_none_or(|(k, _)| *k != key) {
            app.mask = Some((key, render::island_mask(pixmap, rect, radius)));
        }
        let mask = app.mask.as_ref().and_then(|(_, m)| m.as_ref());
        if let Some(old) = old_view {
            let old_content = ui::layout(&old, wd, hd, &app.palette);
            render::draw_content(pixmap, mask, &mut app.text, &old_content, rect, s, old_alpha);
        }
        render::draw_content(pixmap, mask, &mut app.text, &content, rect, s, new_alpha);
        app.content = content;
        app.content_rect = Some((rect, s));
        // The window follows the slide offset (whole pixels), carrying the island.
        let (dx, dy) = (app.slide.0.value.round(), app.slide.1.value.round());
        let (win_x, win_y) = (layout.x + dx as i32, layout.y + dy as i32);
        app.island_origin = Some((win_x as f32 + rect.x, win_y as f32 + rect.y));
        let surface = app.surface.as_mut()?;
        render::to_bgra_area(pixmap, surface.pixels(), area);
        let dirty = (area != PxRect::full(pw, ph)).then_some(RECT { left: area.x0, top: area.y0, right: area.x1, bottom: area.y1 });

        // Keep the acrylic backdrop tucked inside the island's edge, deep
        // enough that its rounded corners stay within the island's curve.
        let op = match (app.backdrop, app.palette.backdrop.is_some()) {
            (Some(bd), true) => {
                let (inset, region_radius) = if bd.dwm_rounds() {
                    // Windows 11: DWM's fixed 4 or 8 px corners.
                    let dwm_radius = backdrop::dwm_corner_radius(app.config.corner_radius) * s;
                    (backdrop::corner_inset(radius, dwm_radius, s.max(1.0)), 0.0)
                } else {
                    // Windows 10: a region following the island's own curve,
                    // just inside its border.
                    let inset = s.max(1.0);
                    (inset, (radius - inset).max(0.0))
                };
                let (sx, sy) = (win_x as f32 + rect.x, win_y as f32 + rect.y);
                let (x0, y0) = ((sx + inset).ceil() as i32, (sy + inset).ceil() as i32);
                let (x1, y1) = ((sx + rect.w - inset).floor() as i32, (sy + rect.h - inset).floor() as i32);
                let placement = backdrop::Placement {
                    x: x0,
                    y: y0,
                    w: x1 - x0,
                    h: y1 - y0,
                    radius: region_radius.round() as i32,
                };
                if placement.w > 0 && placement.h > 0 {
                    let show = !app.backdrop_shown;
                    app.backdrop_shown = true;
                    BackdropOp::Place(bd, placement, show)
                } else if app.backdrop_shown {
                    // Too small to show (e.g. the startup dot): hide it, and
                    // remember that, so it's shown again once there's room.
                    app.backdrop_shown = false;
                    BackdropOp::Hide(bd)
                } else {
                    BackdropOp::Nothing
                }
            }
            (Some(bd), false) if app.backdrop_shown => {
                app.backdrop_shown = false;
                BackdropOp::Hide(bd)
            }
            _ => BackdropOp::Nothing,
        };
        Some((app.hwnd, surface.dc, layout, op, (win_x, win_y), dirty))
    })
    .flatten();

    let Some((hwnd, dc, layout, op, (win_x, win_y), dirty)) = job else {
        return Ok(());
    };
    match op {
        BackdropOp::Place(bd, placement, show) => bd.place(hwnd, placement, show),
        BackdropOp::Hide(bd) => bd.hide(),
        BackdropOp::Nothing => {}
    }
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    let (dst, size, src) = (POINT { x: win_x, y: win_y }, SIZE { cx: layout.w, cy: layout.h }, POINT { x: 0, y: 0 });
    let info = UPDATELAYEREDWINDOWINFO {
        cbSize: size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
        hdcDst: HDC::default(),
        pptDst: &dst,
        psize: &size,
        hdcSrc: dc,
        pptSrc: &src,
        crKey: COLORREF(0),
        pblend: &blend,
        dwFlags: ULW_ALPHA,
        // Only the changed part of the canvas needs to reach the screen.
        prcDirty: dirty.as_ref().map_or(std::ptr::null(), |r| r as *const RECT),
    };
    unsafe { UpdateLayeredWindowIndirect(hwnd, &info).ok() }
}

fn report(result: Result<()>) {
    if let Err(e) = result {
        eprintln!("island: {e}");
    }
}

fn cancel_collapse(hwnd: HWND) {
    unsafe {
        let _ = KillTimer(Some(hwnd), COLLAPSE_TIMER);
    }
}

/// Refresh the resting island's date and time, and wake again exactly when
/// the minute changes (or stop, if the clock is turned off).
fn update_clock(hwnd: HWND) {
    let (hour, minute) = clock::hour_minute();
    let (needed, ring) = with_app(|a| {
        let clock = a.config.show_clock.then(clock::now);
        a.island.set_clock(clock);
        a.dirty = true;
        // Ring any alarm due this minute (only once per minute).
        let mut ring = false;
        if a.last_alarm_minute != Some((hour, minute)) {
            a.last_alarm_minute = Some((hour, minute));
            let before = a.island.ringing();
            if a.island.check_alarms(hour, minute, Instant::now()) == Some(Effect::SaveAlarms) {
                save_alarms(a);
            }
            ring = a.island.ringing() && !before;
            if ring {
                a.retarget();
            }
        }
        (a.config.show_clock || a.island.alarms_armed(), ring)
    })
    .unwrap_or((false, false));
    if ring {
        diag::log("alarm ringing");
        cancel_collapse(hwnd);
        sync_tick(hwnd);
    }
    unsafe {
        if needed {
            SetTimer(Some(hwnd), CLOCK_TIMER, clock::ms_to_next_minute(), None);
        } else {
            let _ = KillTimer(Some(hwnd), CLOCK_TIMER);
        }
    }
}

/// Write the island's alarm list back to the config file.
fn save_alarms(a: &mut App) {
    let list = a.island.alarms().to_vec();
    a.config.alarms = list.iter().map(|al| al.to_config()).collect();
    config::save("alarms", &alarms::to_toml(&list));
}

/// Run the content clock only while something live is on the island, and
/// only as fast as what's showing needs.
fn sync_tick(hwnd: HWND) {
    let change = with_app(|a| {
        let now = Instant::now();
        let want = if a.island.animating() {
            ANIMATE_MS
        } else if a.island.needs_tick(now) {
            TICK_MS
        } else {
            0
        };
        (want != a.tick_ms).then(|| {
            a.tick_ms = want;
            want
        })
    })
    .flatten();
    unsafe {
        match change {
            Some(0) => {
                let _ = KillTimer(Some(hwnd), TICK_TIMER);
            }
            Some(ms) => {
                SetTimer(Some(hwnd), TICK_TIMER, ms, None);
            }
            None => {}
        }
    }
}

fn show_hud(hwnd: HWND, hud: Hud) {
    with_app(|a| {
        a.island.show_hud(hud, Instant::now());
        a.retarget();
        a.dirty = true;
    });
    sync_tick(hwnd);
}

fn apply(hwnd: HWND, action: Action) {
    cancel_collapse(hwnd);
    let opening = action == Action::OpenNotice;
    let notice = with_app(|a| {
        let now = Instant::now();
        let notice = if opening { a.island.current_notice(now) } else { None };
        match a.island.handle(action, now) {
            Some(Effect::Media(command)) => {
                if let Some(media) = &a.media {
                    media.send(command);
                }
            }
            Some(Effect::SaveAlarms) => save_alarms(a),
            None => {}
        }
        a.retarget();
        a.dirty = true;
        notice
    })
    .flatten();
    // Alarms may have been switched on or off: (re)arm the minute check.
    update_clock(hwnd);
    // Opening launches another app: do it outside the state borrow.
    if let Some(n) = notice {
        open::open(&n);
    }
    sync_tick(hwnd);
    flush_pending_relayout();
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEMOVE => {
            cancel_collapse(hwnd);
            let entered = with_app(|a| {
                let entered = !a.hovered;
                if entered {
                    a.hovered = true;
                    a.retarget();
                }
                entered
            });
            if entered == Some(true) {
                // Ask for WM_MOUSELEAVE when the cursor leaves the island's pixels.
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                unsafe {
                    let _ = TrackMouseEvent(&mut tme);
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            let collapse = with_app(|a| {
                a.hovered = false;
                a.retarget();
                a.island.expanded() && a.island.can_auto_collapse()
            });
            if collapse == Some(true) {
                unsafe { SetTimer(Some(hwnd), COLLAPSE_TIMER, COLLAPSE_AFTER_MS, None) };
            }
            flush_pending_relayout();
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == COLLAPSE_TIMER => {
            cancel_collapse(hwnd);
            if with_app(|a| a.island.can_auto_collapse()) == Some(true) {
                apply(hwnd, Action::Collapse);
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == CLOCK_TIMER => {
            update_clock(hwnd);
            LRESULT(0)
        }
        // Clock changed, time zone changed, or the PC woke up: refresh now.
        WM_TIMECHANGE_MSG => {
            update_clock(hwnd);
            LRESULT(0)
        }
        WM_POWERBROADCAST if wparam.0 == PBT_APMRESUMEAUTOMATIC => {
            update_clock(hwnd);
            LRESULT(1)
        }
        WM_TIMER if wparam.0 == DOCK_POLL_TIMER => {
            check_dock();
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == ZORDER_TIMER => {
            unsafe {
                let _ = KillTimer(Some(hwnd), ZORDER_TIMER);
            }
            reassert_topmost();
            LRESULT(0)
        }
        // Explorer restarted: the taskbar is a new window; re-dock to it and
        // put the tray icon back.
        m if m != 0 && m == TASKBAR_CREATED.load(Ordering::Relaxed) => {
            report(relayout());
            let tray = Tray::add(hwnd, WM_APP_TRAY, system::dark_mode());
            with_app(|a| a.tray = tray);
            LRESULT(0)
        }
        WM_APP_TRAY => {
            let event = (lparam.0 & 0xFFFF) as u32;
            if event == WM_LBUTTONUP || event == WM_RBUTTONUP {
                open_menu(hwnd);
            }
            LRESULT(0)
        }
        WM_APP_CONFIG => {
            apply_config_file();
            LRESULT(0)
        }
        WM_APP_APPBAR => {
            match wparam.0 as u32 {
                ABN_FULLSCREENAPP => update_fullscreen(),
                // Auto-hide was switched on or off.
                ABN_STATECHANGE => {
                    report(relayout());
                    refresh_theme();
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TICK_TIMER => {
            let (event, beep) = with_app(|a| {
                let now = Instant::now();
                if a.hovered {
                    // Don't let a notification vanish while you're reaching for it.
                    a.island.hold_notice(now);
                }
                let event = a.island.tick(now);
                a.retarget();
                a.dirty = true;
                // A ringing alarm beeps every couple of seconds until handled.
                let beep = a.island.ringing() && a.last_beep.is_none_or(|t| now - t >= ALARM_BEEP_EVERY);
                if beep {
                    a.last_beep = Some(now);
                }
                (event, beep)
            })
            .unwrap_or((None, false));
            if event.is_some() {
                cancel_collapse(hwnd);
            }
            if event == Some(Event::TimerFinished) || beep {
                unsafe {
                    let _ = MessageBeep(if beep { MB_ICONEXCLAMATION } else { MB_ICONASTERISK });
                }
            }
            sync_tick(hwnd);
            LRESULT(0)
        }
        WM_APP_MEDIA => {
            with_app(|a| {
                // Only the newest state matters.
                let latest = a.media_rx.as_ref().and_then(|rx| rx.try_iter().last());
                if let Some(info) = latest {
                    a.island.set_media(info, Instant::now());
                    a.retarget();
                    a.dirty = true;
                }
            });
            sync_tick(hwnd);
            LRESULT(0)
        }
        WM_APP_NOTICE => {
            with_app(|a| {
                let now = Instant::now();
                let incoming: Vec<Notice> = a.notice_rx.as_ref().map(|rx| rx.try_iter().collect()).unwrap_or_default();
                for n in incoming {
                    a.island.push_notice(n, now);
                }
                a.retarget();
                a.dirty = true;
            });
            sync_tick(hwnd);
            LRESULT(0)
        }
        WM_APP_VOLUME => {
            let (level, muted) = volume::decode(wparam, lparam);
            show_hud(hwnd, Hud::Volume { level, muted });
            LRESULT(0)
        }
        WM_POWERBROADCAST if wparam.0 == PBT_APMPOWERSTATUSCHANGE => {
            let event = with_app(|a| {
                let new = PowerState::read()?;
                let old = a.power.replace(new)?;
                power::battery_event(old, new)
            })
            .flatten();
            if let Some(e) = event {
                show_hud(hwnd, Hud::Battery { percent: e.percent, charging: e.charging, low: e.low });
            }
            LRESULT(1)
        }
        #[cfg(debug_assertions)]
        WM_APP_DEBUG_NOTICE => {
            let samples = [
                ("Google Chrome", "New message from Minh", "Are we still on for 7pm? · messenger.com"),
                ("Discord", "#general", ""),
            ];
            let (app, title, body) = samples[wparam.0 % samples.len()];
            with_app(|a| {
                let n = Notice {
                    app: app.into(),
                    aumid: String::new(),
                    title: title.into(),
                    body: body.into(),
                    icon: None,
                    received: std::time::SystemTime::now(),
                    count: 1,
                };
                a.island.push_notice(n, Instant::now());
                a.retarget();
                a.dirty = true;
            });
            sync_tick(hwnd);
            LRESULT(0)
        }
        #[cfg(debug_assertions)]
        WM_APP_DEBUG_BATTERY => {
            let percent = wparam.0.min(100) as u8;
            show_hud(hwnd, Hud::Battery { percent, charging: lparam.0 & 1 != 0, low: lparam.0 & 2 != 0 });
            LRESULT(0)
        }
        // Click a button to run its action; click anywhere else to expand/collapse.
        WM_LBUTTONUP => {
            let (x, y) = ((lparam.0 & 0xFFFF) as i16 as f32, ((lparam.0 >> 16) & 0xFFFF) as i16 as f32);
            let action = with_app(|a| {
                let on_button = a
                    .content_rect
                    .and_then(|(r, s)| ui::hit(&a.content, (x - r.x) / s, (y - r.y) / s));
                on_button.unwrap_or(if a.island.expanded() { Action::Collapse } else { Action::Expand })
            });
            if let Some(action) = action {
                apply(hwnd, action);
            }
            LRESULT(0)
        }
        // Hotkeys do the same as the menu, and are saved the same way.
        WM_HOTKEY => {
            let command = with_app(|a| match wparam.0 as i32 {
                HOTKEY_ANCHOR => Some(Command::Anchor(a.config.anchor.next())),
                HOTKEY_THEME => Some(Command::Theme(a.config.theme.next())),
                HOTKEY_TASKBAR => Some(Command::ToggleTaskbar),
                _ => None,
            })
            .flatten();
            if let Some(c) = command {
                run_command(hwnd, c);
            }
            LRESULT(0)
        }
        // Right-click the island for the same menu as the tray icon.
        WM_RBUTTONUP => {
            open_menu(hwnd);
            LRESULT(0)
        }
        // Scaling, resolution, taskbar/work-area, light/dark mode, wallpaper
        // or accent changes: re-layout and re-resolve the theme.
        WM_DPICHANGED | WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_DWMCOLORIZATIONCOLORCHANGED => {
            report(relayout());
            refresh_theme();
            // Regional date/time formats may have changed.
            update_clock(hwnd);
            let dark = system::dark_mode();
            with_app(|a| {
                if let Some(t) = a.tray.as_mut() {
                    t.restyle(WM_APP_TRAY, dark);
                }
            });
            LRESULT(0)
        }
        // Clicking must never steal focus from the app you're using.
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_DESTROY => {
            unsafe {
                let mut appbar = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, hWnd: hwnd, ..Default::default() };
                SHAppBarMessage(ABM_REMOVE, &mut appbar);
                PostQuitMessage(0);
            }
            with_app(|a| a.tray = None); // removes the tray icon
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
