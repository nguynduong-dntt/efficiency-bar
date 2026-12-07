//! A countdown timer or stopwatch. Pure: every query takes `now`, so it is
//! fully testable and never touches the clock itself.

use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Countdown(Duration),
    Stopwatch,
}

#[derive(Debug, Clone, Copy)]
pub struct Timer {
    kind: Kind,
    /// Time accumulated in previous runs (before the last pause).
    banked: Duration,
    /// When the current run started, if running.
    running_since: Option<Instant>,
}

impl Timer {
    pub fn countdown(total: Duration, now: Instant) -> Timer {
        Timer { kind: Kind::Countdown(total), banked: Duration::ZERO, running_since: Some(now) }
    }

    pub fn stopwatch(now: Instant) -> Timer {
        Timer { kind: Kind::Stopwatch, banked: Duration::ZERO, running_since: Some(now) }
    }

    pub fn is_stopwatch(&self) -> bool {
        self.kind == Kind::Stopwatch
    }

    pub fn running(&self) -> bool {
        self.running_since.is_some()
    }

    pub fn elapsed(&self, now: Instant) -> Duration {
        self.banked + self.running_since.map_or(Duration::ZERO, |s| now.saturating_duration_since(s))
    }

    pub fn remaining(&self, now: Instant) -> Option<Duration> {
        match self.kind {
            Kind::Countdown(total) => Some(total.saturating_sub(self.elapsed(now))),
            Kind::Stopwatch => None,
        }
    }

    pub fn finished(&self, now: Instant) -> bool {
        self.remaining(now) == Some(Duration::ZERO)
    }

    pub fn toggle(&mut self, now: Instant) {
        match self.running_since.take() {
            Some(since) => self.banked += now.saturating_duration_since(since),
            None => self.running_since = Some(now),
        }
    }

    /// Extend a countdown (no effect on a stopwatch).
    pub fn add(&mut self, extra: Duration) {
        if let Kind::Countdown(total) = &mut self.kind {
            *total += extra;
        }
    }

    /// Ring fill, 0..=1: the remaining fraction of a countdown (shrinks as
    /// time passes), or the sweep through the current minute of a stopwatch.
    pub fn ring(&self, now: Instant) -> f32 {
        match self.kind {
            Kind::Countdown(total) if !total.is_zero() => {
                let left = self.remaining(now).unwrap_or_default();
                (left.as_secs_f32() / total.as_secs_f32()).clamp(0.0, 1.0)
            }
            Kind::Countdown(_) => 0.0,
            Kind::Stopwatch => (self.elapsed(now).as_secs_f32() % 60.0) / 60.0,
        }
    }

    /// Clock text. A countdown rounds up (it shows 5:00 until a full second
    /// has passed, and reaches 0:00 only when done); a stopwatch rounds down.
    pub fn label(&self, now: Instant) -> String {
        let secs = match self.remaining(now) {
            Some(left) => left.as_secs() + u64::from(left.subsec_nanos() > 0),
            None => self.elapsed(now).as_secs(),
        };
        format_clock(secs)
    }
}

/// `m:ss`, or `h:mm:ss` from an hour up.
pub fn format_clock(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, secs % 3600 / 60, secs % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn secs(s: u64) -> Duration {
        Duration::from_secs(s)
    }

    #[test]
    fn countdown_rounds_up_and_finishes() {
        let t0 = Instant::now();
        let t = Timer::countdown(secs(300), t0);
        assert_eq!(t.label(t0), "5:00");
        assert_eq!(t.label(t0 + Duration::from_millis(300)), "5:00");
        assert_eq!(t.label(t0 + secs(1)), "4:59");
        assert_eq!(t.label(t0 + Duration::from_millis(299_100)), "0:01");
        assert!(!t.finished(t0 + Duration::from_millis(299_900)));
        assert!(t.finished(t0 + secs(300)));
        assert_eq!(t.label(t0 + secs(400)), "0:00");
    }

    #[test]
    fn pause_freezes_and_resume_continues() {
        let t0 = Instant::now();
        let mut t = Timer::countdown(secs(60), t0);
        t.toggle(t0 + secs(10)); // pause with 50 s left
        assert!(!t.running());
        assert_eq!(t.label(t0 + secs(1000)), "0:50");
        t.toggle(t0 + secs(1000)); // resume
        assert_eq!(t.label(t0 + secs(1020)), "0:30");
    }

    #[test]
    fn add_extends_countdown_only() {
        let t0 = Instant::now();
        let mut t = Timer::countdown(secs(60), t0);
        t.add(secs(60));
        assert_eq!(t.label(t0), "2:00");
        let mut s = Timer::stopwatch(t0);
        s.add(secs(60));
        assert_eq!(s.label(t0 + secs(5)), "0:05");
    }

    #[test]
    fn ring_shrinks_for_countdown_and_sweeps_for_stopwatch() {
        let t0 = Instant::now();
        let t = Timer::countdown(secs(100), t0);
        assert_eq!(t.ring(t0), 1.0);
        assert!((t.ring(t0 + secs(25)) - 0.75).abs() < 1e-4);
        assert_eq!(t.ring(t0 + secs(200)), 0.0);
        let s = Timer::stopwatch(t0);
        assert!((s.ring(t0 + secs(75)) - 0.25).abs() < 1e-4);
    }

    #[test]
    fn stopwatch_counts_up() {
        let t0 = Instant::now();
        let s = Timer::stopwatch(t0);
        assert_eq!(s.label(t0 + Duration::from_millis(61_900)), "1:01");
        assert!(!s.finished(t0 + secs(99_999)));
    }

    #[test]
    fn formats_hours() {
        assert_eq!(format_clock(0), "0:00");
        assert_eq!(format_clock(59), "0:59");
        assert_eq!(format_clock(3600), "1:00:00");
        assert_eq!(format_clock(3725), "1:02:05");
    }
}
