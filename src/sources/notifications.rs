//! Notifications from other apps (browsers' web-push, chat apps, …), read
//! through Windows' UserNotificationListener.
//!
//! Windows only allows this for an app with a package identity whose user has
//! granted "notification access", so Island must run as its registered sparse
//! package (see `packaging/README.md`). Unpackaged, this source quietly stays
//! off and everything else works as usual.
//!
//! The listener's change event isn't available to desktop apps, so a worker
//! thread polls once a second and forwards notifications it hasn't seen.

use super::media::{Art, decode_stream};
use std::collections::HashSet;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;
use windows::Foundation::Size;
use windows::UI::Notifications::Management::{UserNotificationListener, UserNotificationListenerAccessStatus};
use windows::UI::Notifications::{KnownNotificationBindings, NotificationKinds, UserNotification};
use windows::Win32::Foundation::APPMODEL_ERROR_NO_PACKAGE;
use windows::Win32::Storage::Packaging::Appx::GetCurrentPackageFullName;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};

const POLL: Duration = Duration::from_secs(1);

/// One notification, ready to show.
#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    /// Source app, e.g. "Google Chrome", "Discord".
    pub app: String,
    pub title: String,
    pub body: String,
    pub icon: Option<Art>,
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
        eprintln!(
            "island: notifications are off: they need the packaged build \
             (one-time setup, see packaging\\README.md)"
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
        eprintln!(
            "island: notification access was denied. Allow it in Settings → \
             Privacy & security → Notifications → Island, then restart Island."
        );
        return Ok(());
    }
    eprintln!("island: listening for notifications");

    // Don't replay what's already in the notification center at startup.
    let mut seen: HashSet<u32> = current(&listener)?.iter().filter_map(|n| n.Id().ok()).collect();
    loop {
        std::thread::sleep(POLL);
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
    let info = n.AppInfo().ok()?.DisplayInfo().ok()?;
    let app = info.DisplayName().ok()?.to_string();
    let binding = n.Notification().ok()?.Visual().ok()?.GetBinding(&KnownNotificationBindings::ToastGeneric().ok()?).ok()?;
    let texts: Vec<String> = binding
        .GetTextElements()
        .ok()?
        .into_iter()
        .filter_map(|t| t.Text().ok())
        .map(|s| s.to_string())
        .collect();
    let (title, body) = split_texts(&texts, &app);
    let icon = info
        .GetLogo(Size { Width: 64.0, Height: 64.0 })
        .ok()
        .and_then(|logo| logo.OpenReadAsync().ok()?.get().ok())
        .and_then(|stream| decode_stream(&stream))
        .map(|(art, _)| art);
    Some(Notice { app, title, body, icon })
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
    fn unpackaged_test_process_has_no_identity() {
        assert!(!has_identity());
    }
}
