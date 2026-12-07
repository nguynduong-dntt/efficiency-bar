//! Watch the config folder and tell the island window when the file changes,
//! so edits apply as soon as you save. Uses a Windows change notification:
//! the thread sleeps until something is written, using no CPU.

use std::path::Path;
use std::time::Duration;
use windows::Win32::Foundation::{HWND, LPARAM, WAIT_OBJECT_0, WPARAM};
use windows::Win32::Storage::FileSystem::{
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FindFirstChangeNotificationW,
    FindNextChangeNotification,
};
use windows::Win32::System::Threading::{INFINITE, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::HSTRING;

/// Editors often write a file in several steps; wait for them to finish.
const SETTLE: Duration = Duration::from_millis(200);

/// Post `message` to `hwnd` whenever something in `dir` is written.
pub fn spawn(dir: &Path, hwnd: HWND, message: u32) {
    let dir = HSTRING::from(dir.as_os_str());
    let hwnd = hwnd.0 as isize;
    std::thread::Builder::new()
        .name("island-config-watch".into())
        .spawn(move || unsafe {
            let flags = FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_FILE_NAME;
            let Ok(handle) = FindFirstChangeNotificationW(&dir, false, flags) else {
                crate::diag::log("could not watch the config folder; restart Island to apply edits");
                return;
            };
            loop {
                if WaitForSingleObject(handle, INFINITE) != WAIT_OBJECT_0 {
                    return;
                }
                std::thread::sleep(SETTLE);
                let _ = PostMessageW(Some(HWND(hwnd as *mut _)), message, WPARAM(0), LPARAM(0));
                if FindNextChangeNotification(handle).is_err() {
                    return;
                }
            }
        })
        .expect("spawn config watcher");
}
