//! Notifications from other apps (browsers' web-push, chat apps, …), read
//! through Windows' UserNotificationListener.
//!
//! Windows only allows this for an app with a package identity whose user has
//! granted "notification access", so Island must run as its registered sparse
//! package (see `packaging/README.md`). Unpackaged, this source quietly stays
//! off and everything else works as usual.
//!
//! A worker thread waits for the listener's change event (falling back to
//! checking once a second if Windows refuses it) and forwards notifications
//! it hasn't seen yet.

use super::media::{Art, decode_stream};
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, SystemTime};
use tiny_skia::{IntSize, Pixmap};
use windows::Foundation::{Size, TypedEventHandler};
use windows::UI::Notifications::UserNotificationChangedEventArgs;
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits, GetObjectW, HBITMAP,
    ReleaseDC,
};
use windows::Win32::UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_ICONONLY, SIIGBF_RESIZETOFIT};
use windows::core::HSTRING;
use windows::UI::Notifications::Management::{UserNotificationListener, UserNotificationListenerAccessStatus};
use windows::UI::Notifications::{KnownNotificationBindings, NotificationKinds, UserNotification};
use windows::Win32::Foundation::APPMODEL_ERROR_NO_PACKAGE;
use windows::Win32::Storage::Packaging::Appx::GetCurrentPackageFullName;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};

const POLL: Duration = Duration::from_secs(1);
/// App icons are fetched at this size (physical pixels).
const ICON_PX: i32 = 96;

/// One notification, ready to show.
#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    /// Source app, e.g. "Google Chrome", "Discord".
    pub app: String,
    /// The app's AppUserModelID, used to open it when the banner is clicked.
    pub aumid: String,
    pub title: String,
    pub body: String,
    pub icon: Option<Art>,
    /// When it arrived (wall clock, to match files it may refer to).
    pub received: SystemTime,
    /// How many notifications from this app this banner stands for (a fast
    /// chat shows its newest message with a count, instead of queueing).
    pub count: u32,
}

/// Whether this process runs with a package identity (the sparse package).
pub fn has_identity() -> bool {
    let mut len = 0u32;
    let status = unsafe { GetCurrentPackageFullName(&mut len, None) };
    status != APPMODEL_ERROR_NO_PACKAGE
}

/// Start listening; each new notification is queued and `notify` is called.
pub fn spawn(notify: impl Fn() + Send + 'static) -> Receiver<Notice> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("island-notifications".into())
        .spawn(move || {
            if let Err(e) = worker(&tx, &notify) {
                eprintln!("island: notifications stopped: {e}");
            }
        })
        .expect("spawn notification thread");
    rx
}

fn worker(out: &Sender<Notice>, notify: &dyn Fn()) -> windows_core::Result<()> {
    if !has_identity() {
        crate::diag::log(
            "notifications are off: they need the packaged build (one-time setup, see packaging\\README.md)",
        );
        return Ok(());
    }
    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
    }
    let listener = UserNotificationListener::Current()?;
    let mut access = listener.GetAccessStatus()?;
    if access == UserNotificationListenerAccessStatus::Unspecified {
        // First run: Windows asks you to allow access.
        access = listener.RequestAccessAsync()?.get()?;
    }
    if access != UserNotificationListenerAccessStatus::Allowed {
        crate::diag::log(
            "notification access was denied. Allow it in Settings > Privacy & security > \
             Notifications > Island, then restart Island.",
        );
        return Ok(());
    }
    // Best: Windows tells us when the notification list changes, so we only
    // look then. If the event is refused, check once a second instead.
    let (changed_tx, changed_rx) = mpsc::channel::<()>();
    let handler = TypedEventHandler::<UserNotificationListener, UserNotificationChangedEventArgs>::new(move |_, _| {
        let _ = changed_tx.send(());
        Ok(())
    });
    let event_driven = listener.NotificationChanged(&handler).is_ok();
    crate::diag::log(if event_driven {
        "listening for notifications (event-driven)"
    } else {
        "listening for notifications (checking once a second)"
    });

    // Don't replay what's already in the notification center at startup.
    let mut seen: HashSet<u32> = current(&listener)?.iter().filter_map(|n| n.Id().ok()).collect();
    loop {
        if event_driven {
            if changed_rx.recv().is_err() {
                return Ok(());
            }
            // Several changes often arrive together; take them in one pass.
            while changed_rx.try_recv().is_ok() {}
        } else {
            std::thread::sleep(POLL);
        }
        let list = current(&listener)?;
        let mut now_present = HashSet::with_capacity(list.len());
        for n in &list {
            let Ok(id) = n.Id() else { continue };
            now_present.insert(id);
            if !seen.contains(&id) {
                if let Some(notice) = read(n) {
                    if out.send(notice).is_err() {
                        return Ok(());
                    }
                    notify();
                }
            }
        }
        // Forget dismissed ones so the set doesn't grow forever.
        seen = now_present;
    }
}

fn current(listener: &UserNotificationListener) -> windows_core::Result<Vec<UserNotification>> {
    Ok(listener.GetNotificationsAsync(NotificationKinds::Toast)?.get()?.into_iter().collect())
}

fn read(n: &UserNotification) -> Option<Notice> {
    let app_info = n.AppInfo().ok()?;
    let aumid = app_info.AppUserModelId().map(|s| s.to_string()).unwrap_or_default();
    let info = app_info.DisplayInfo().ok()?;
    let app = info.DisplayName().ok()?.to_string();
    let texts: Vec<String> = n
        .Notification()
        .ok()
        .and_then(|t| t.Visual().ok())
        .and_then(|v| v.GetBinding(&KnownNotificationBindings::ToastGeneric().ok()?).ok())
        .and_then(|b| b.GetTextElements().ok())
        .map(|els| els.into_iter().filter_map(|t| t.Text().ok()).map(|s| s.to_string()).collect())
        .unwrap_or_default();
    let (title, body) = split_texts(&texts, &app);

    // Store apps provide a logo; desktop apps (Discord, browsers) don't, so
    // fall back to the icon the Start menu shows for the app.
    let icon = info
        .GetLogo(Size { Width: 64.0, Height: 64.0 })
        .ok()
        .and_then(|logo| logo.OpenReadAsync().ok()?.get().ok())
        .and_then(|stream| decode_stream(&stream))
        .map(|(art, _)| art)
        .or_else(|| shell_icon(&aumid));

    crate::diag::log(&format!(
        "notification from {app:?} ({aumid}): {} text line(s), icon {}",
        texts.len(),
        if icon.is_some() { "found" } else { "missing" }
    ));
    Some(Notice { app, aumid, title, body, icon, received: SystemTime::now(), count: 1 })
}

/// An app's icon as the Start menu shows it, via `shell:AppsFolder\<AUMID>`.
/// Works for desktop apps (Discord, Brave, Chrome) and Store apps alike.
fn shell_icon(aumid: &str) -> Option<Art> {
    if aumid.is_empty() {
        return None;
    }
    unsafe {
        let path = HSTRING::from(format!("shell:AppsFolder\\{aumid}"));
        let factory: IShellItemImageFactory = SHCreateItemFromParsingName(&path, None).ok()?;
        let size = SIZE { cx: ICON_PX, cy: ICON_PX };
        let bitmap = factory.GetImage(size, SIIGBF_RESIZETOFIT | SIIGBF_ICONONLY).ok()?;
        let pixels = bitmap_pixels(bitmap);
        let _ = DeleteObject(bitmap.into());
        let (w, h, bgra) = pixels?;
        Some(Art(Arc::new(bgra_to_pixmap(w, h, bgra)?)))
    }
}

/// Copy an HBITMAP's pixels out as top-down 32-bit BGRA.
unsafe fn bitmap_pixels(bitmap: HBITMAP) -> Option<(u32, u32, Vec<u8>)> {
    unsafe {
        let mut info = BITMAP::default();
        if GetObjectW(bitmap.into(), size_of::<BITMAP>() as i32, Some(&mut info as *mut BITMAP as *mut _)) == 0 {
            return None;
        }
        let (w, h) = (info.bmWidth, info.bmHeight.abs());
        if w <= 0 || h <= 0 {
            return None;
        }
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let dc = GetDC(None);
        let rows = GetDIBits(dc, bitmap, 0, h as u32, Some(buf.as_mut_ptr() as *mut _), &mut bmi, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        (rows == h).then_some((w as u32, h as u32, buf))
    }
}

/// Premultiplied BGRA (as the shell returns icons) → a tiny-skia pixmap.
/// Bitmaps without any alpha are treated as opaque.
fn bgra_to_pixmap(w: u32, h: u32, mut px: Vec<u8>) -> Option<Pixmap> {
    let has_alpha = px.chunks_exact(4).any(|p| p[3] != 0);
    for p in px.chunks_exact_mut(4) {
        p.swap(0, 2);
        if !has_alpha {
            p[3] = 255;
        }
    }
    Pixmap::from_vec(px, IntSize::from_wh(w, h)?)
}

/// A toast's text lines → (title, body). The first non-empty line is the
/// title (or the app name if there is none); the rest join into the body.
fn split_texts(texts: &[String], app: &str) -> (String, String) {
    let mut lines = texts.iter().map(|t| t.trim()).filter(|t| !t.is_empty());
    let title = lines.next().unwrap_or(app).to_string();
    let body = lines.collect::<Vec<_>>().join(" · ");
    (title, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn title_and_body_from_toast_lines() {
        assert_eq!(
            split_texts(&strings(&["New message", "Hey, are you free?", "discord.com"]), "Chrome"),
            ("New message".into(), "Hey, are you free? · discord.com".into())
        );
        assert_eq!(split_texts(&strings(&["Only a title"]), "Edge"), ("Only a title".into(), String::new()));
    }

    #[test]
    fn empty_toast_uses_app_name() {
        assert_eq!(split_texts(&strings(&["", "  "]), "Slack"), ("Slack".into(), String::new()));
    }

    #[test]
    fn shell_bitmaps_become_rgba() {
        // One premultiplied BGRA pixel (blue, half alpha) and one transparent.
        let pm = bgra_to_pixmap(2, 1, vec![128, 0, 0, 128, 0, 0, 0, 0]).unwrap();
        assert_eq!(&pm.data()[..4], &[0, 0, 128, 128]);
        // No alpha anywhere: treated as opaque.
        let pm = bgra_to_pixmap(1, 1, vec![10, 20, 30, 0]).unwrap();
        assert_eq!(pm.data(), &[30, 20, 10, 255]);
    }
}
