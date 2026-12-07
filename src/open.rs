//! What happens when you click a notification banner.
//!
//! Windows doesn't let other apps trigger a notification's own click action,
//! so Island opens the app that sent it (by its AppUserModelID, the way the
//! Start menu does). Snipping Tool gets a special case: its "screenshot"
//! notification opens the screenshot it just saved.

use crate::sources::notifications::Notice;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_Screenshots, KF_FLAG_DEFAULT, SHGetKnownFolderPath, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, w};

/// Snipping Tool's app ID starts with this.
const SNIPPING_TOOL: &str = "Microsoft.ScreenSketch";
/// A screenshot counts as "the one the notification is about" if it was
/// saved this close to the notification's arrival.
const SCREENSHOT_WINDOW: Duration = Duration::from_secs(60);
const IMAGE_EXTENSIONS: [&str; 4] = ["png", "jpg", "jpeg", "gif"];

pub fn open(notice: &Notice) {
    let target = if notice.aumid.starts_with(SNIPPING_TOOL) {
        screenshots_folder().and_then(|dir| newest_image(&dir, notice.received))
    } else {
        None
    };
    match target {
        Some(file) => {
            crate::diag::log("opening the screenshot from Snipping Tool's notification");
            shell_open(file.as_os_str());
        }
        None if !notice.aumid.is_empty() => {
            crate::diag::log(&format!("opening {:?} from its notification", notice.app));
            shell_open(format!("shell:AppsFolder\\{}", notice.aumid).as_ref());
        }
        None => crate::diag::log(&format!("can't open {:?}: it didn't say which app it is", notice.app)),
    }
}

fn shell_open(target: &std::ffi::OsStr) {
    let target = HSTRING::from(target);
    unsafe {
        ShellExecuteW(None, w!("open"), &target, None, None, SW_SHOWNORMAL);
    }
}

/// `Pictures\Screenshots`, wherever the user has moved it.
fn screenshots_folder() -> Option<PathBuf> {
    unsafe {
        let raw = SHGetKnownFolderPath(&FOLDERID_Screenshots, KF_FLAG_DEFAULT, None).ok()?;
        let path = raw.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(raw.0 as *const _));
        path
    }
}

/// The newest image in `dir` saved within a minute of `around`.
fn newest_image(dir: &Path, around: SystemTime) -> Option<PathBuf> {
    let files = std::fs::read_dir(dir).ok()?.filter_map(|e| {
        let e = e.ok()?;
        let modified = e.metadata().ok()?.modified().ok()?;
        Some((e.path(), modified))
    });
    pick_recent(files, around)
}

/// Pure part of `newest_image`: among (path, modified) pairs, the newest
/// image file modified within `SCREENSHOT_WINDOW` of `around`.
fn pick_recent(files: impl Iterator<Item = (PathBuf, SystemTime)>, around: SystemTime) -> Option<PathBuf> {
    files
        .filter(|(path, _)| {
            path.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| IMAGE_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
        })
        .filter(|(_, modified)| {
            let gap = modified.duration_since(around).or_else(|e| Ok::<_, ()>(e.duration())).unwrap_or_default();
            gap <= SCREENSHOT_WINDOW
        })
        .max_by_key(|(_, modified)| *modified)
        .map(|(path, _)| path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_screenshot_saved_with_the_notification() {
        let now = SystemTime::now();
        let files = vec![
            (PathBuf::from("old.png"), now - Duration::from_secs(3600)),
            (PathBuf::from("Screenshot 1.png"), now - Duration::from_secs(2)),
            (PathBuf::from("notes.txt"), now),
        ];
        assert_eq!(pick_recent(files.into_iter(), now), Some(PathBuf::from("Screenshot 1.png")));
    }

    #[test]
    fn ignores_old_screenshots_when_autosave_is_off() {
        let now = SystemTime::now();
        let files = vec![(PathBuf::from("last week.png"), now - Duration::from_secs(7 * 86_400))];
        assert_eq!(pick_recent(files.into_iter(), now), None);
    }

    #[test]
    fn newest_wins_and_extensions_are_case_insensitive() {
        let now = SystemTime::now();
        let files = vec![
            (PathBuf::from("a.PNG"), now - Duration::from_secs(10)),
            (PathBuf::from("b.jpg"), now - Duration::from_secs(1)),
        ];
        assert_eq!(pick_recent(files.into_iter(), now), Some(PathBuf::from("b.jpg")));
    }
}
