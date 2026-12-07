//! Master volume changes, pushed by Windows Core Audio the moment they
//! happen (volume keys, the taskbar slider, apps changing the master level).
//!
//! A COM callback registered on the default output device posts each change
//! straight to the island window as a message. A small background thread
//! re-registers when the default output device changes (e.g. headphones).

use std::time::Duration;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};
use windows::Win32::Media::Audio::{
    AUDIO_VOLUME_NOTIFICATION_DATA, IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows_core::implement;

/// How often to check whether the default output device changed.
const DEVICE_CHECK: Duration = Duration::from_secs(2);

/// Volume as sent in a window message: WPARAM = level in thousandths,
/// LPARAM = 1 if muted.
pub fn decode(wparam: WPARAM, lparam: LPARAM) -> (f32, bool) {
    ((wparam.0 as f32 / 1000.0).clamp(0.0, 1.0), lparam.0 != 0)
}

fn encode(level: f32, muted: bool) -> (WPARAM, LPARAM) {
    (WPARAM((level.clamp(0.0, 1.0) * 1000.0).round() as usize), LPARAM(muted as isize))
}

#[implement(IAudioEndpointVolumeCallback)]
struct Listener {
    hwnd: isize,
    message: u32,
}

impl IAudioEndpointVolumeCallback_Impl for Listener_Impl {
    fn OnNotify(&self, data: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> windows_core::Result<()> {
        // SAFETY: Core Audio passes valid notification data for the duration of the call.
        let Some(data) = (unsafe { data.as_ref() }) else { return Ok(()) };
        let (wparam, lparam) = encode(data.fMasterVolume, data.bMuted.as_bool());
        unsafe { PostMessageW(Some(HWND(self.hwnd as *mut _)), self.message, wparam, lparam) }
    }
}

/// Start listening; changes arrive at `hwnd` as `message`.
pub fn spawn(hwnd: HWND, message: u32) {
    let hwnd = hwnd.0 as isize;
    std::thread::Builder::new()
        .name("island-volume".into())
        .spawn(move || {
            if let Err(e) = watch(hwnd, message) {
                eprintln!("island: volume HUD unavailable: {e}");
            }
        })
        .expect("spawn volume thread");
}

fn watch(hwnd: isize, message: u32) -> windows_core::Result<()> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let callback: IAudioEndpointVolumeCallback = Listener { hwnd, message }.into();
        let mut current: Option<(String, IAudioEndpointVolume)> = None;

        loop {
            let default = devices.GetDefaultAudioEndpoint(eRender, eConsole).ok().and_then(|device| {
                let raw = device.GetId().ok()?;
                let id = raw.to_string().ok();
                CoTaskMemFree(Some(raw.0 as *const _));
                Some((id?, device))
            });
            let changed = match (&current, &default) {
                (Some((a, _)), Some((b, _))) => a != b,
                (None, None) => false,
                _ => true,
            };
            if changed {
                if let Some((_, volume)) = current.take() {
                    let _ = volume.UnregisterControlChangeNotify(&callback);
                }
                if let Some((id, device)) = default {
                    let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
                    volume.RegisterControlChangeNotify(&callback)?;
                    current = Some((id, volume));
                }
            }
            std::thread::sleep(DEVICE_CHECK);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_round_trip() {
        for (level, muted) in [(0.0, false), (0.45, true), (1.0, false)] {
            let (w, l) = encode(level, muted);
            let (back, m) = decode(w, l);
            assert!((back - level).abs() < 0.001 && m == muted);
        }
        // Out-of-range input is clamped.
        assert_eq!(decode(encode(1.7, false).0, LPARAM(0)).0, 1.0);
    }
}
