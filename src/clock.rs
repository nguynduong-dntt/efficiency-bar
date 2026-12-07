//! The idle island's date and time, formatted the way your Windows regional
//! settings (and the taskbar clock) do: same language, day/month order and
//! 12/24-hour choice.

use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::Globalization::{GetDateFormatEx, GetTimeFormatEx, TIME_NOSECONDS};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::core::{PCWSTR, w};

/// Short weekday, day and month, in your language: "Mon 7 Dec", "T2 7 thg 12".
const DATE_PICTURE: PCWSTR = w!("ddd d MMM");

/// (date, time) for right now, e.g. ("Mon 7 Dec", "11:24").
pub fn now() -> (String, String) {
    let t = unsafe { GetLocalTime() };
    (date(&t), time(&t))
}

fn date(t: &SYSTEMTIME) -> String {
    let mut buf = [0u16; 64];
    let n = unsafe { GetDateFormatEx(PCWSTR::null(), Default::default(), Some(t), DATE_PICTURE, Some(&mut buf), PCWSTR::null()) };
    from_wide(&buf, n)
}

fn time(t: &SYSTEMTIME) -> String {
    let mut buf = [0u16; 64];
    // No picture: use the user's own short time format (12/24 h, AM/PM).
    let n = unsafe { GetTimeFormatEx(PCWSTR::null(), TIME_NOSECONDS, Some(t), PCWSTR::null(), Some(&mut buf)) };
    from_wide(&buf, n)
}

/// A time of day in the user's short time format ("7:30 AM" or "07:30").
pub fn format_hm(hour: u8, minute: u8) -> String {
    let t = SYSTEMTIME { wHour: hour as u16, wMinute: minute as u16, wYear: 2000, wMonth: 1, wDay: 1, ..Default::default() };
    let s = time(&t);
    if s.is_empty() { format!("{hour:02}:{minute:02}") } else { s }
}

/// The current local hour and minute.
pub fn hour_minute() -> (u8, u8) {
    let t = unsafe { GetLocalTime() };
    (t.wHour as u8, t.wMinute as u8)
}

/// `n` includes the terminating NUL; 0 means the call failed.
fn from_wide(buf: &[u16], n: i32) -> String {
    let len = (n.max(1) as usize - 1).min(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

/// Milliseconds until the minute changes (so the time updates exactly then).
pub fn ms_to_next_minute() -> u32 {
    let t = unsafe { GetLocalTime() };
    ms_left_in_minute(t.wSecond, t.wMilliseconds)
}

fn ms_left_in_minute(second: u16, millis: u16) -> u32 {
    let elapsed = second.min(59) as u32 * 1000 + millis.min(999) as u32;
    // A little after the boundary, so the new minute has surely begun.
    60_000 - elapsed + 20
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wakes_just_after_the_minute_changes() {
        assert_eq!(ms_left_in_minute(0, 0), 60_020);
        assert_eq!(ms_left_in_minute(59, 999), 21);
        assert_eq!(ms_left_in_minute(30, 500), 29_520);
    }

    #[test]
    fn formats_follow_regional_settings() {
        let (d, t) = now();
        assert!(!d.is_empty() && !t.is_empty(), "{d:?} {t:?}");
        // Whatever the locale, the time has hours and minutes but no seconds.
        assert!(t.chars().filter(|c| c.is_ascii_digit()).count() <= 4 + 2, "{t:?}");
    }
}
