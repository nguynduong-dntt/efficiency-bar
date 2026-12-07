//! A small diagnostic log at `%APPDATA%\island\island.log`.
//!
//! The release build has no console, so this is where you can see, e.g.,
//! which apps' notifications arrived. It records events, never message
//! content, and starts over once it passes 256 KB.

use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_BYTES: u64 = 256 * 1024;

pub fn path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("island").join("island.log"))
}

/// Write a line to stderr and the log file. (Tests only print: they must
/// never write into the real log in your AppData.)
pub fn log(message: &str) {
    eprintln!("island: {message}");
    if cfg!(test) {
        return;
    }
    let Some(path) = path() else { return };
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_BYTES) {
        let _ = std::fs::remove_file(&path);
    }
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "[{}] {message}", clock(secs));
    }
}

/// UTC `HH:MM:SS` for a Unix timestamp.
fn clock(secs: u64) -> String {
    let s = secs % 86_400;
    format!("{:02}:{:02}:{:02} UTC", s / 3600, s % 3600 / 60, s % 60)
}

#[cfg(test)]
mod tests {
    #[test]
    fn clock_format() {
        assert_eq!(super::clock(0), "00:00:00 UTC");
        assert_eq!(super::clock(86_400 + 3_723), "01:02:03 UTC");
    }
}
