//! Live Windows appearance settings: light/dark mode, accent color, wallpaper.

use super::color::Rgba;
use std::ffi::{OsString, c_void};
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::Graphics::Dwm::DwmGetColorizationColor;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETDESKWALLPAPER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};
use windows::core::{BOOL, PCWSTR};

const PERSONALIZE: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
/// Fallback accent: Windows' default blue.
const DEFAULT_ACCENT: Rgba = Rgba::rgb(0, 120, 212);

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn read_dword(subkey: &str, value: &str) -> Option<u32> {
    let (k, v) = (wide(subkey), wide(value));
    let mut data = 0u32;
    let mut size = size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(k.as_ptr()),
            PCWSTR(v.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut c_void),
            Some(&mut size),
        )
    };
    (status == ERROR_SUCCESS).then_some(data)
}

fn read_string(subkey: &str, value: &str) -> Option<String> {
    let (k, v) = (wide(subkey), wide(value));
    let mut buf = [0u16; 256];
    let mut size = (buf.len() * 2) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(k.as_ptr()),
            PCWSTR(v.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut c_void),
            Some(&mut size),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

/// Whether the shell (taskbar, Start, flyouts) is in dark mode. The island is
/// a shell-like surface, so it follows the system setting rather than apps'.
pub fn dark_mode() -> bool {
    read_dword(PERSONALIZE, "SystemUsesLightTheme").is_none_or(|light| light == 0)
}

pub fn accent() -> Rgba {
    let mut argb = 0u32;
    let mut opaque = BOOL(0);
    match unsafe { DwmGetColorizationColor(&mut argb, &mut opaque) } {
        Ok(()) => Rgba::rgb((argb >> 16) as u8, (argb >> 8) as u8, argb as u8),
        Err(_) => DEFAULT_ACCENT,
    }
}

/// Whether the taskbar icons are left-aligned (Windows 11 defaults to centered).
pub fn taskbar_left_aligned() -> bool {
    read_dword(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced", "TaskbarAl") == Some(0)
}

/// Whether the taskbar's Widgets button is shown (Windows 11 shows it by default).
pub fn taskbar_widgets() -> bool {
    read_dword(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced", "TaskbarDa") != Some(0)
}

/// The current desktop wallpaper image, if one is set.
pub fn wallpaper_path() -> Option<PathBuf> {
    let mut buf = [0u16; 1024];
    unsafe {
        SystemParametersInfoW(
            SPI_GETDESKWALLPAPER,
            buf.len() as u32,
            Some(buf.as_mut_ptr() as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .ok()?;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    (len > 0).then(|| PathBuf::from(OsString::from_wide(&buf[..len])))
}

/// The desktop's solid background color (used when no wallpaper image is set).
pub fn background_color() -> Option<Rgba> {
    parse_rgb_triplet(&read_string(r"Control Panel\Colors", "Background")?)
}

/// Parse the registry's `"R G B"` color format.
fn parse_rgb_triplet(s: &str) -> Option<Rgba> {
    let mut parts = s.split_whitespace().map(|p| p.parse::<u8>().ok());
    let (r, g, b) = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(Rgba::rgb(r, g, b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_registry_rgb() {
        assert_eq!(parse_rgb_triplet("0 99 177"), Some(Rgba::rgb(0, 99, 177)));
        assert_eq!(parse_rgb_triplet(" 1  2 3 "), Some(Rgba::rgb(1, 2, 3)));
        assert_eq!(parse_rgb_triplet("1 2"), None);
        assert_eq!(parse_rgb_triplet("1 2 300"), None);
        assert_eq!(parse_rgb_triplet("1 2 3 4"), None);
    }
}
