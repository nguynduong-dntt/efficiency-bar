//! What the island is doing: which activity is live, whether it's expanded,
//! and what view to draw. Pure and clock-free (every call takes `now`).

use crate::anim::shape::Mode;
use crate::sources::timer::Timer;
use std::time::{Duration, Instant};

/// How long "Time's up" stays before dismissing itself.
pub const ALERT_TIMEOUT: Duration = Duration::from_secs(60);

/// Something the user asked for, by clicking the island or one of its buttons.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Expand,
    Collapse,
    /// Start a countdown of this many seconds.
    StartTimer(u64),
    StartStopwatch,
    PauseResume,
    /// +1 min on a running countdown, or a fresh 1-minute timer after "Time's up".
    AddMinute,
    Stop,
    Dismiss,
}

/// A snapshot of what to draw. Recomputed every frame.
#[derive(Debug, Clone, PartialEq)]
pub enum View {
    /// Resting, nothing live.
    Empty,
    /// Expanded with nothing live: quick-start buttons.
    Picker,
    Timer { label: String, ring: f32, running: bool, stopwatch: bool, compact: bool },
    /// A countdown just finished.
    Done { compact: bool },
}

impl View {
    /// Same layout (so a change is just new numbers, not a crossfade).
    pub fn same_kind(&self, other: &View) -> bool {
        match (self, other) {
            (View::Empty, View::Empty) | (View::Picker, View::Picker) => true,
            (View::Timer { compact: a, stopwatch: s, .. }, View::Timer { compact: b, stopwatch: t, .. }) => {
                a == b && s == t
            }
            (View::Done { compact: a }, View::Done { compact: b }) => a == b,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    TimerFinished,
}

#[derive(Debug, Default)]
pub struct Island {
    timer: Option<Timer>,
    alert_since: Option<Instant>,
    expanded: bool,
}

impl Island {
    pub fn mode(&self) -> Mode {
        if self.expanded {
            Mode::Expanded
        } else if self.timer.is_some() || self.alert_since.is_some() {
            Mode::Compact
        } else {
            Mode::Idle
        }
    }

    pub fn expanded(&self) -> bool {
        self.expanded
    }

    pub fn view(&self, now: Instant) -> View {
        let compact = !self.expanded;
        if self.alert_since.is_some() {
            return View::Done { compact };
        }
        match &self.timer {
            Some(t) => View::Timer {
                label: t.label(now),
                ring: t.ring(now),
                running: t.running(),
                stopwatch: t.is_stopwatch(),
                compact,
            },
            None if self.expanded => View::Picker,
            None => View::Empty,
        }
    }

    pub fn handle(&mut self, action: Action, now: Instant) {
        match action {
            Action::Expand => self.expanded = true,
            Action::Collapse => self.expanded = false,
            Action::StartTimer(secs) => self.start(Timer::countdown(Duration::from_secs(secs), now)),
            Action::StartStopwatch => self.start(Timer::stopwatch(now)),
            Action::PauseResume => {
                if let Some(t) = &mut self.timer {
                    t.toggle(now);
                }
            }
            Action::AddMinute => match &mut self.timer {
                Some(t) => t.add(Duration::from_secs(60)),
                None => self.start(Timer::countdown(Duration::from_secs(60), now)),
            },
            Action::Stop => {
                self.timer = None;
                self.expanded = false;
            }
            Action::Dismiss => {
                self.alert_since = None;
                self.expanded = false;
            }
        }
    }

    fn start(&mut self, timer: Timer) {
        self.timer = Some(timer);
        self.alert_since = None;
        self.expanded = false;
    }

    /// "Time's up" waits for you; everything else collapses on its own.
    pub fn can_auto_collapse(&self) -> bool {
        self.alert_since.is_none()
    }

    /// Whether anything changes over time (so the clock must keep ticking).
    pub fn needs_tick(&self) -> bool {
        self.timer.is_some() || self.alert_since.is_some()
    }

    pub fn tick(&mut self, now: Instant) -> Option<Event> {
        if self.timer.as_ref().is_some_and(|t| t.finished(now)) {
            self.timer = None;
            self.alert_since = Some(now);
            self.expanded = true;
            return Some(Event::TimerFinished);
        }
        if self.alert_since.is_some_and(|since| now.saturating_duration_since(since) >= ALERT_TIMEOUT) {
            self.alert_since = None;
            self.expanded = false;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn secs(s: u64) -> Duration {
        Duration::from_secs(s)
    }

    #[test]
    fn idle_expands_to_picker() {
        let t0 = Instant::now();
        let mut i = Island::default();
        assert_eq!((i.mode(), i.view(t0)), (Mode::Idle, View::Empty));
        i.handle(Action::Expand, t0);
        assert_eq!((i.mode(), i.view(t0)), (Mode::Expanded, View::Picker));
        i.handle(Action::Collapse, t0);
        assert_eq!(i.mode(), Mode::Idle);
    }

    #[test]
    fn starting_a_timer_collapses_to_compact() {
        let t0 = Instant::now();
        let mut i = Island::default();
        i.handle(Action::Expand, t0);
        i.handle(Action::StartTimer(300), t0);
        assert_eq!(i.mode(), Mode::Compact);
        match i.view(t0 + secs(1)) {
            View::Timer { label, compact, running, .. } => {
                assert_eq!(label, "4:59");
                assert!(compact && running);
            }
            v => panic!("unexpected {v:?}"),
        }
        assert!(i.needs_tick());
    }

    #[test]
    fn finishing_alerts_until_dismissed() {
        let t0 = Instant::now();
        let mut i = Island::default();
        i.handle(Action::StartTimer(10), t0);
        assert_eq!(i.tick(t0 + secs(5)), None);
        assert_eq!(i.tick(t0 + secs(10)), Some(Event::TimerFinished));
        assert_eq!(i.view(t0 + secs(10)), View::Done { compact: false });
        assert!(!i.can_auto_collapse());
        i.handle(Action::Dismiss, t0 + secs(12));
        assert_eq!((i.mode(), i.view(t0 + secs(12))), (Mode::Idle, View::Empty));
        assert!(!i.needs_tick());
    }

    #[test]
    fn alert_times_out() {
        let t0 = Instant::now();
        let mut i = Island::default();
        i.handle(Action::StartTimer(1), t0);
        i.tick(t0 + secs(1));
        i.tick(t0 + secs(1) + ALERT_TIMEOUT);
        assert_eq!(i.mode(), Mode::Idle);
    }

    #[test]
    fn add_minute_after_alert_restarts() {
        let t0 = Instant::now();
        let mut i = Island::default();
        i.handle(Action::StartTimer(1), t0);
        i.tick(t0 + secs(1));
        i.handle(Action::AddMinute, t0 + secs(2));
        assert!(matches!(i.view(t0 + secs(2)), View::Timer { ref label, .. } if label == "1:00"));
        assert_eq!(i.mode(), Mode::Compact);
    }

    #[test]
    fn pause_and_stop() {
        let t0 = Instant::now();
        let mut i = Island::default();
        i.handle(Action::StartStopwatch, t0);
        i.handle(Action::Expand, t0);
        i.handle(Action::PauseResume, t0 + secs(3));
        assert!(matches!(i.view(t0 + secs(50)), View::Timer { ref label, running: false, stopwatch: true, .. } if label == "0:03"));
        i.handle(Action::Stop, t0 + secs(50));
        assert_eq!(i.mode(), Mode::Idle);
    }

    #[test]
    fn same_kind_ignores_numbers() {
        let a = View::Timer { label: "1:00".into(), ring: 1.0, running: true, stopwatch: false, compact: true };
        let b = View::Timer { label: "0:59".into(), ring: 0.9, running: false, stopwatch: false, compact: true };
        let c = View::Timer { label: "0:59".into(), ring: 0.9, running: true, stopwatch: false, compact: false };
        assert!(a.same_kind(&b));
        assert!(!a.same_kind(&c));
        assert!(!View::Empty.same_kind(&View::Picker));
    }
}
