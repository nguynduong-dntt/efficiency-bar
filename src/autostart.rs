//! "Start with Windows": a per-user entry under
//! `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, pointing at this exe.

use std::ffi::c_void;
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};
use windows::core::PCWSTR;

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const NAME: &str = crate::APP_NAME;
/// The entry's name before the app was renamed; cleaned up on the next change.
const OLD_NAME: &str = "Island";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The command line registered for startup: this exe, quoted.
fn command() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    Some(format!("\"{}\"", exe.display()))
}

pub fn enabled() -> bool {
    has_value(NAME) || has_value(OLD_NAME)
}

fn has_value(name: &str) -> bool {
    let (key, name) = (wide(RUN), wide(name));
    let mut size = 0u32;
    let status = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()), RRF_RT_REG_SZ, None, None, Some(&mut size))
    };
    status == ERROR_SUCCESS
}

pub fn set(on: bool) {
    let (key, name, old) = (wide(RUN), wide(NAME), wide(OLD_NAME));
    unsafe {
        let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(old.as_ptr()));
    }
    let status = unsafe {
        if on {
            let Some(cmd) = command() else { return };
            let data = wide(&cmd);
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                PCWSTR(key.as_ptr()),
                PCWSTR(name.as_ptr()),
                REG_SZ.0,
                Some(data.as_ptr() as *const c_void),
                (data.len() * 2) as u32,
            )
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()))
        }
    };
    crate::diag::log(&match status {
        ERROR_SUCCESS => format!("start with Windows {}", if on { "on" } else { "off" }),
        e => format!("could not change start with Windows: {e:?}"),
    });
}
