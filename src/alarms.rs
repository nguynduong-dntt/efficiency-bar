//! Alarms: a time of day, once or every day, on or off. Stored in the config
//! file as short strings like "07:30 daily on", so they're easy to read and
//! edit by hand too.

/// At most this many alarms (they all fit on the island at once).
pub const MAX_ALARMS: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Alarm {
    pub hour: u8,
    pub minute: u8,
    /// Rings every day; otherwise rings once and switches itself off.
    pub daily: bool,
    pub on: bool,
}

impl Alarm {
    /// Parse "HH:MM [once|daily] [on|off]" (repeat and state are optional).
    pub fn parse(s: &str) -> Option<Alarm> {
        let mut parts = s.split_whitespace();
        let (h, m) = parts.next()?.split_once(':')?;
        let (hour, minute) = (h.parse::<u8>().ok()?, m.parse::<u8>().ok()?);
        if hour > 23 || minute > 59 {
            return None;
        }
        let mut alarm = Alarm { hour, minute, daily: false, on: true };
        for word in parts {
            match word.to_ascii_lowercase().as_str() {
                "daily" => alarm.daily = true,
                "once" => alarm.daily = false,
                "on" => alarm.on = true,
                "off" => alarm.on = false,
                _ => return None,
            }
        }
        Some(alarm)
    }

    pub fn to_config(self) -> String {
        format!(
            "{:02}:{:02} {} {}",
            self.hour,
            self.minute,
            if self.daily { "daily" } else { "once" },
            if self.on { "on" } else { "off" }
        )
    }

    /// Step the hour (wrapping around midnight).
    pub fn add_hours(&mut self, delta: i32) {
        self.hour = (self.hour as i32 + delta).rem_euclid(24) as u8;
    }

    /// Step the minutes in 5-minute steps, snapping to the 5-minute grid.
    pub fn add_minutes(&mut self, delta: i32) {
        let snapped = (self.minute as i32 / 5) * 5;
        let base = if delta > 0 || snapped == self.minute as i32 { snapped } else { snapped + 5 };
        self.minute = (base + delta).rem_euclid(60) as u8;
    }
}

/// Parse the config's alarm list, skipping (and reporting) mistakes.
pub fn from_config(lines: &[String]) -> Vec<Alarm> {
    lines
        .iter()
        .filter_map(|l| {
            let parsed = Alarm::parse(l);
            if parsed.is_none() {
                crate::diag::log(&format!("ignoring alarm {l:?}: expected like \"07:30 daily on\""));
            }
            parsed
        })
        .take(MAX_ALARMS)
        .collect()
}

/// A TOML array literal for saving the list.
pub fn to_toml(alarms: &[Alarm]) -> String {
    let items: Vec<String> = alarms.iter().map(|a| format!("\"{}\"", a.to_config())).collect();
    format!("[{}]", items.join(", "))
}

/// Indices of the alarms that should ring at this hour and minute.
pub fn due(alarms: &[Alarm], hour: u8, minute: u8) -> Vec<usize> {
    alarms
        .iter()
        .enumerate()
        .filter(|(_, a)| a.on && a.hour == hour && a.minute == minute)
        .map(|(i, _)| i)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_round_trips() {
        let a = Alarm::parse("07:30 daily on").unwrap();
        assert_eq!(a, Alarm { hour: 7, minute: 30, daily: true, on: true });
        assert_eq!(Alarm::parse(&a.to_config()), Some(a));
        assert_eq!(Alarm::parse("6:05"), Some(Alarm { hour: 6, minute: 5, daily: false, on: true }));
        assert_eq!(Alarm::parse("23:59 once off").map(|a| a.on), Some(false));
    }

    #[test]
    fn rejects_bad_alarms() {
        for bad in ["", "7", "24:00", "07:60", "07:30 weekly", "aa:bb"] {
            assert_eq!(Alarm::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn steps_wrap_and_snap() {
        let mut a = Alarm { hour: 23, minute: 58, daily: false, on: true };
        a.add_hours(1);
        assert_eq!(a.hour, 0);
        a.add_minutes(5); // 58 snaps to 55, then +5 = 60 -> 0
        assert_eq!(a.minute, 0);
        a.add_minutes(-5);
        assert_eq!(a.minute, 55);
        let mut b = Alarm { hour: 7, minute: 32, daily: false, on: true };
        b.add_minutes(-5); // 32 snaps up to 35, then -5 = 30
        assert_eq!(b.minute, 30);
    }

    #[test]
    fn finds_due_alarms_that_are_on() {
        let list = vec![
            Alarm { hour: 7, minute: 30, daily: true, on: true },
            Alarm { hour: 7, minute: 30, daily: false, on: false },
            Alarm { hour: 8, minute: 0, daily: false, on: true },
        ];
        assert_eq!(due(&list, 7, 30), vec![0]);
        assert_eq!(due(&list, 8, 0), vec![2]);
        assert!(due(&list, 9, 0).is_empty());
    }

    #[test]
    fn config_list_round_trip_and_cap() {
        let lines: Vec<String> = ["07:30 daily on", "bogus", "08:00 once off", "09:00", "10:00"].iter().map(|s| s.to_string()).collect();
        let list = from_config(&lines);
        assert_eq!(list.len(), MAX_ALARMS);
        assert_eq!(to_toml(&list[..1]), "[\"07:30 daily on\"]");
    }
}
