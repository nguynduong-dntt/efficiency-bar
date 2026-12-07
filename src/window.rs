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
use crate::backdrop::{self, Backdrop};
use crate::config::Config;
use crate::island::state::{Action, Event, Hud, Island, View};
use crate::placement::{self, Anchor, Rect};
use crate::render::{self, IslandRect};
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
use tiny_skia::Pixmap;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Diagnostics::Debug::MessageBeep;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Error, Result, w};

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

/// Re-check our z-order shortly after a foreground change.
const ZORDER_TIMER: usize = 3;
const ZORDER_RECHECK_MS: u32 = 150;

/// With an auto-hiding taskbar, check whether it's shown this often.
const DOCK_POLL_TIMER: usize = 4;
const DOCK_POLL_MS: u32 = 250;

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
    config: Config,
    anchor: Anchor,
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
    surface: Option<Surface>,
    /// A frame must be presented even if nothing is moving (e.g. after relayout).
    dirty: bool,
    last_tick: Option<Instant>,
    theme: ThemeKind,
    palette: Palette,
    wallpaper: Wallpaper,
    /// Acrylic window for the Blur theme (None if it couldn't be created).
    backdrop: Option<Backdrop>,
    backdrop_shown: bool,
    /// Taskbar mode is on (it may still fall back if no bottom taskbar exists).
    taskbar_mode: bool,
    /// WinEvent hooks used while docked (z-order and taskbar movement).
    hooks: Vec<HWINEVENTHOOK>,
    /// Polling an auto-hiding taskbar's position.
    dock_polling: bool,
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
        self.dirty || !self.shape.settled() || self.fade_from.is_some()
    }

    fn retarget(&mut self) {
        let mode = self.island.mode(Instant::now());
        let (bw, bh) = self.base();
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
            w!("Island"),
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

        let shape = IslandShape::new(config.width, config.height);
        let text = TextRenderer::new();
        let palette = theme::resolve(
            config.theme,
            &theme::Inputs {
                dark: true,
                accent: system::accent(),
                solid: config.color,
                wallpaper: None,
                border: config.border,
            },
        );
        APP.with(|a| {
            *a.borrow_mut() = Some(App {
                hwnd,
                anchor: config.anchor,
                taskbar_mode: config.taskbar,
                hooks: Vec::new(),
                dock_polling: false,
                pending_relayout: false,
                theme: config.theme,
                palette,
                wallpaper: Wallpaper::default(),
                backdrop,
                backdrop_shown: false,
                config,
                island: Island::new(Instant::now()),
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
                surface: None,
                dirty: true,
                last_tick: None,
            })
        });

        relayout()?;
        refresh_theme();
        frame()?;
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);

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
        // Notifications (no-op unless running as the registered package).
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

/// Full rect, work area and DPI of the primary monitor (multi-monitor comes in M9).
fn primary_monitor() -> Result<(Rect, Rect, u32)> {
    unsafe {
        let monitor = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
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
        let wallpaper = match (a.theme, a.layout) {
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
            dark,
            accent,
            solid: a.config.color,
            wallpaper,
            border: a.config.border,
        };
        a.palette = theme::resolve(a.theme, &inputs);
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
    let (monitor, work, dpi) = primary_monitor()?;
    let Some((cfg, anchor, taskbar_mode, old, interacting)) = with_app(|a| {
        (a.config.clone(), a.anchor, a.taskbar_mode, a.layout, a.island.expanded() || a.hovered)
    }) else {
        return Ok(());
    };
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
            t.rect,
            t.tray_left,
            t.left_aligned,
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
        a.layout = Some(Layout { monitor, dpi, x, y, w: cw, h: ch, anchor, base, docked: dock.is_some() });
        if let Some(s) = surface {
            a.surface = Some(s);
            a.pixmap = Pixmap::new(cw as u32, ch as u32);
        }
        a.pending_relayout = false;
        a.retarget();
        a.dirty = true;
    });
    if let Some(t) = found {
        TASKBAR_HWND.store(t.hwnd.0 as isize, Ordering::Relaxed);
    }
    // Watch the taskbar whenever taskbar mode is on, docked or not; with
    // auto-hide also poll, as Windows doesn't reliably report its slide.
    let watch = found.is_some();
    sync_hooks(watch);
    sync_dock_poll(watch && taskbar::auto_hide());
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
    let Some((monitor, docked)) = with_app(|a| a.layout.map(|l| (l.monitor, l.docked))).flatten() else {
        return;
    };
    let shown = taskbar::query(monitor).is_some_and(|t| taskbar::fully_shown(t.rect, monitor));
    if shown != docked {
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

/// Install the foreground-change hook while taskbar mode is watching the
/// taskbar: the taskbar is topmost too and comes to the front when clicked,
/// so re-assert our place above it (and re-check whether it's shown).
///
/// Taskbar *movement* isn't hooked: location-change events fire for every
/// object in Explorer, the mouse cursor included, which kept the CPU busy.
/// Size changes arrive as WM_SETTINGCHANGE; auto-hide sliding is polled.
fn sync_hooks(watch: bool) {
    let Some(installed) = with_app(|a| !a.hooks.is_empty()) else {
        return;
    };
    match (watch, installed) {
        (true, false) => {
            let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
            let hook = unsafe {
                SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(win_event), 0, 0, flags)
            };
            if !hook.is_invalid() {
                with_app(|a| a.hooks = vec![hook]);
            }
        }
        (false, true) => unhook_all(),
        _ => {}
    }
}

fn unhook_all() {
    for hook in with_app(|a| std::mem::take(&mut a.hooks)).unwrap_or_default() {
        unsafe {
            let _ = UnhookWinEvent(hook);
        }
    }
}

/// WinEvent callback (delivered on our thread via the message loop).
unsafe extern "system" fn win_event(
    _hook: HWINEVENTHOOK,
    event: u32,
    _hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if event == EVENT_SYSTEM_FOREGROUND {
        check_dock();
        reassert_topmost();
        // The taskbar may raise itself again a moment later; check once more.
        if let Some(own) = with_app(|a| a.hwnd) {
            unsafe { SetTimer(Some(own), ZORDER_TIMER, ZORDER_RECHECK_MS, None) };
        }
    }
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

/// Advance the springs, draw, and present one frame.
fn frame() -> Result<()> {
    let job = with_app(|app| {
        let layout = app.layout?;
        let now = Instant::now();
        let dt = app.last_tick.map_or(1.0 / 60.0, |t| (now - t).as_secs_f32());
        app.shape.step(dt);
        let settled = app.shape.settled();
        if settled {
            app.shape.snap();
            app.last_tick = None;
        } else {
            app.last_tick = Some(now);
        }
        app.dirty = false;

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
        let view = app.island.view(now);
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

        let radius = app.config.corner_radius * s;
        let pixmap = app.pixmap.as_mut()?;
        render::draw_frame(pixmap, rect, radius, &app.palette, s);
        let mask = render::island_mask(pixmap, rect, radius);
        if let Some(old) = old_view {
            let old_content = ui::layout(&old, wd, hd, &app.palette);
            render::draw_content(pixmap, mask.as_ref(), &mut app.text, &old_content, rect, s, old_alpha);
        }
        render::draw_content(pixmap, mask.as_ref(), &mut app.text, &content, rect, s, new_alpha);
        app.content = content;
        app.content_rect = Some((rect, s));
        let surface = app.surface.as_mut()?;
        render::to_bgra(pixmap, surface.pixels());

        // Keep the acrylic backdrop tucked inside the island's edge, deep
        // enough that DWM's rounded corners stay within the island's curve.
        let op = match (app.backdrop, app.palette.backdrop.is_some()) {
            (Some(bd), true) => {
                let dwm_radius = backdrop::dwm_corner_radius(app.config.corner_radius) * s;
                let inset = backdrop::corner_inset(radius, dwm_radius, s.max(1.0));
                let (sx, sy) = (layout.x as f32 + rect.x, layout.y as f32 + rect.y);
                let (x0, y0) = ((sx + inset).ceil() as i32, (sy + inset).ceil() as i32);
                let (x1, y1) = ((sx + rect.w - inset).floor() as i32, (sy + rect.h - inset).floor() as i32);
                let placement = backdrop::Placement {
                    x: x0,
                    y: y0,
                    w: x1 - x0,
                    h: y1 - y0,
                };
                let show = !app.backdrop_shown;
                app.backdrop_shown = true;
                BackdropOp::Place(bd, placement, show)
            }
            (Some(bd), false) if app.backdrop_shown => {
                app.backdrop_shown = false;
                BackdropOp::Hide(bd)
            }
            _ => BackdropOp::Nothing,
        };
        Some((app.hwnd, surface.dc, layout, op))
    })
    .flatten();

    let Some((hwnd, dc, layout, op)) = job else {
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
    unsafe {
        UpdateLayeredWindow(
            hwnd,
            None,
            Some(&POINT { x: layout.x, y: layout.y }),
            Some(&SIZE { cx: layout.w, cy: layout.h }),
            Some(dc),
            Some(&POINT { x: 0, y: 0 }),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        )
    }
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
    with_app(|a| {
        if let Some(command) = a.island.handle(action, Instant::now()) {
            if let Some(media) = &a.media {
                media.send(command);
            }
        }
        a.retarget();
        a.dirty = true;
    });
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
        // Explorer restarted: the taskbar is a new window; re-dock to it.
        m if m != 0 && m == TASKBAR_CREATED.load(Ordering::Relaxed) => {
            unhook_all();
            report(relayout());
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TICK_TIMER => {
            let event = with_app(|a| {
                let event = a.island.tick(Instant::now());
                a.retarget();
                a.dirty = true;
                event
            });
            if event.flatten() == Some(Event::TimerFinished) {
                cancel_collapse(hwnd);
                unsafe {
                    let _ = MessageBeep(MB_ICONASTERISK);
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
                let n = Notice { app: app.into(), title: title.into(), body: body.into(), icon: None };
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
        WM_HOTKEY => {
            match wparam.0 as i32 {
                HOTKEY_ANCHOR => {
                    with_app(|a| {
                        a.anchor = a.anchor.next();
                        eprintln!("island: anchor -> {:?}", a.anchor);
                    });
                    report(relayout());
                    refresh_theme();
                }
                HOTKEY_TASKBAR => {
                    with_app(|a| {
                        a.taskbar_mode = !a.taskbar_mode;
                        eprintln!("island: taskbar mode {}", if a.taskbar_mode { "on" } else { "off" });
                    });
                    report(relayout());
                    refresh_theme();
                }
                HOTKEY_THEME => {
                    with_app(|a| {
                        a.theme = a.theme.next();
                        eprintln!("island: theme -> {:?}", a.theme);
                    });
                    refresh_theme();
                }
                _ => {}
            }
            LRESULT(0)
        }
        // Right-click quits (a tray menu replaces this in M9).
        WM_RBUTTONUP => {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        // Scaling, resolution, taskbar/work-area, light/dark mode, wallpaper
        // or accent changes: re-layout and re-resolve the theme.
        WM_DPICHANGED | WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_DWMCOLORIZATIONCOLORCHANGED => {
            report(relayout());
            refresh_theme();
            LRESULT(0)
        }
        // Clicking must never steal focus from the app you're using.
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
