//! What the island is doing: which activities are live, which one wins the
//! compact view, whether it's expanded, and what view to draw.
//! Pure and clock-free (every call takes `now`).
//!
//! Priority while not expanded: "Time's up" > an incoming notification (5 s,
//! queued one after another) > a volume/battery HUD (for a moment) > music
//! playing (with a running timer shown alongside) > timer > music paused
//! within the last 30 s > nothing.

use crate::anim::shape::Mode;
use crate::sources::media::{Art, MediaCommand, MediaInfo};
use crate::sources::notifications::Notice;
use std::collections::VecDeque;
use crate::sources::timer::{Timer, format_clock};
use std::time::{Duration, Instant};

/// How long "Time's up" stays before dismissing itself.
pub const ALERT_TIMEOUT: Duration = Duration::from_secs(60);
/// How long paused music stays on the compact island.
pub const PAUSED_LINGER: Duration = Duration::from_secs(30);
/// How long a volume or battery HUD stays after the last change.
pub const HUD_TIME: Duration = Duration::from_millis(1600);
/// How long each notification shows.
pub const NOTICE_TIME: Duration = Duration::from_secs(5);
/// Notifications waiting their turn; older extras are dropped.
pub const NOTICE_QUEUE: usize = 3;
/// While hovered, a notification always has at least this long left.
pub const NOTICE_HOLD: Duration = Duration::from_millis(1500);

/// A brief heads-up display.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Hud {
    Volume { level: f32, muted: bool },
    Battery { percent: u8, charging: bool, low: bool },
}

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
    MediaToggle,
    MediaNext,
    MediaPrevious,
    /// Switch the expanded card between music and timer.
    FocusMedia,
    FocusTimer,
    /// Close the notification showing (the next queued one follows).
    DismissNotice,
    /// Open what the notification is about (the window does the opening),
    /// then move on like Dismiss.
    OpenNotice,
}

/// The timer squeezed in beside music.
#[derive(Debug, Clone, PartialEq)]
pub struct TimerMini {
    pub label: String,
    pub running: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MediaView {
    pub compact: bool,
    pub app: String,
    pub title: String,
    pub artist: String,
    pub art: Option<Art>,
    pub accent: Option<crate::theme::color::Rgba>,
    pub playing: bool,
    /// (fraction played, elapsed label, remaining label)
    pub progress: Option<(f32, String, String)>,
    pub can_prev: bool,
    pub can_next: bool,
    pub timer: Option<TimerMini>,
    /// Seconds since start, drives the waveform animation.
    pub t: f32,
}

/// A snapshot of what to draw. Recomputed every frame.
#[derive(Debug, Clone, PartialEq)]
pub enum View {
    /// Resting, nothing live.
    Empty,
    /// Resting: the date on one side, the time on the other.
    Clock { date: String, time: String },
    /// Expanded with no timer: quick-start buttons (and a way back to music).
    Picker { media: bool },
    Timer { label: String, ring: f32, running: bool, stopwatch: bool, compact: bool, media: bool },
    /// A countdown just finished.
    Done { compact: bool },
    Media(MediaView),
    Hud(Hud),
    Notice(Notice),
}

impl View {
    /// Same layout (so a change is just new numbers, not a crossfade).
    pub fn same_kind(&self, other: &View) -> bool {
        match (self, other) {
            (View::Empty, View::Empty) | (View::Clock { .. }, View::Clock { .. }) => true,
            (View::Picker { media: a }, View::Picker { media: b }) => a == b,
            (
                View::Timer { compact: a, stopwatch: s, media: m, .. },
                View::Timer { compact: b, stopwatch: t, media: n, .. },
            ) => a == b && s == t && m == n,
            (View::Done { compact: a }, View::Done { compact: b }) => a == b,
            (View::Media(a), View::Media(b)) => {
                a.compact == b.compact
                    && a.timer.is_some() == b.timer.is_some()
                    && a.progress.is_some() == b.progress.is_some()
                    && a.title == b.title
                    && a.art == b.art
            }
            // Level changes update in place; volume ↔ battery crossfades.
            (View::Hud(a), View::Hud(b)) => std::mem::discriminant(a) == std::mem::discriminant(b),
            // A newer message from the same app updates the banner in place
            // (instantly); another app's notification crossfades in.
            (View::Notice(a), View::Notice(b)) => !a.aumid.is_empty() && a.aumid == b.aumid,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    TimerFinished,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Focus {
    Media,
    Timer,
}

#[derive(Debug)]
pub struct Island {
    timer: Option<Timer>,
    alert_since: Option<Instant>,
    expanded: bool,
    media: Option<MediaInfo>,
    /// When the music went from playing to paused.
    paused_since: Option<Instant>,
    focus: Focus,
    epoch: Instant,
    /// The current HUD and when it disappears.
    hud: Option<(Hud, Instant)>,
    /// The notification showing (and until when), and those waiting.
    notice: Option<(Notice, Instant)>,
    notices: VecDeque<Notice>,
    /// Date and time for the resting island (None = show nothing at rest).
    clock: Option<(String, String)>,
}

impl Island {
    pub fn new(now: Instant) -> Island {
        Island {
            timer: None,
            alert_since: None,
            expanded: false,
            media: None,
            paused_since: None,
            focus: Focus::Media,
            epoch: now,
            hud: None,
            notice: None,
            notices: VecDeque::new(),
            clock: None,
        }
    }

    /// The resting island's date and time text, or None to show nothing.
    pub fn set_clock(&mut self, clock: Option<(String, String)>) {
        self.clock = clock;
    }

    /// What to show when nothing is live.
    fn resting(&self) -> View {
        match &self.clock {
            Some((date, time)) => View::Clock { date: date.clone(), time: time.clone() },
            None => View::Empty,
        }
    }

    fn notice_at(&self, now: Instant) -> Option<&Notice> {
        self.notice.as_ref().filter(|(_, until)| now < *until).map(|(n, _)| n)
    }

    /// An incoming notification. The newest always shows right away:
    /// - from the same app as the banner on screen, it replaces it in place
    ///   (counting how many it stands for), so a fast chat keeps up;
    /// - from another app, it takes over, and the interrupted one goes back
    ///   to the front of the queue;
    /// - while expanded, it waits, merged with any others from its app.
    pub fn push_notice(&mut self, mut notice: Notice, now: Instant) {
        let same_app = |n: &Notice| !notice.aumid.is_empty() && n.aumid == notice.aumid;
        // Anything still waiting from this app is superseded by the newest.
        let before = self.notices.len();
        let merged: u32 = self.notices.iter().filter(|n| same_app(n)).map(|n| n.count).sum();
        self.notices.retain(|n| !same_app(n));
        if self.notices.len() != before {
            notice.count += merged;
        }

        if self.expanded {
            self.notices.push_back(notice);
            while self.notices.len() > NOTICE_QUEUE {
                self.notices.pop_front();
            }
            return;
        }
        match self.notice.take() {
            Some((current, until)) if now < until && same_app(&current) => notice.count += current.count,
            Some((current, until)) if now < until => self.notices.push_front(current),
            _ => {}
        }
        self.notice = Some((notice, now + NOTICE_TIME));
    }

    /// The notification on screen right now, if any.
    pub fn current_notice(&self, now: Instant) -> Option<Notice> {
        if self.expanded { None } else { self.notice_at(now).cloned() }
    }

    /// Keep the notification up while the pointer is on it (you may be
    /// about to click it); it gets a moment more after you move away.
    pub fn hold_notice(&mut self, now: Instant) {
        if let Some((_, until)) = self.notice.as_mut().filter(|(_, until)| now < *until) {
            *until = (*until).max(now + NOTICE_HOLD);
        }
    }

    /// Show the next queued notification (if the island is free for it).
    fn next_notice(&mut self, now: Instant) {
        self.notice = None;
        if !self.expanded {
            self.notice = self.notices.pop_front().map(|n| (n, now + NOTICE_TIME));
        }
    }

    fn hud_at(&self, now: Instant) -> Option<Hud> {
        self.hud.filter(|(_, until)| now < *until).map(|(hud, _)| hud)
    }

    /// Flash a HUD (or refresh the one showing). Ignored while expanded:
    /// you're already looking at the island and it shouldn't jump.
    pub fn show_hud(&mut self, hud: Hud, now: Instant) {
        if !self.expanded {
            self.hud = Some((hud, now + HUD_TIME));
        }
    }

    fn music_playing(&self) -> bool {
        self.media.as_ref().is_some_and(|m| m.playing)
    }

    /// Music worth showing on the compact island: playing, or paused recently.
    fn music_live(&self, now: Instant) -> bool {
        self.music_playing()
            || (self.media.is_some()
                && self.paused_since.is_some_and(|p| now.saturating_duration_since(p) < PAUSED_LINGER))
    }

    pub fn mode(&self, now: Instant) -> Mode {
        if self.expanded {
            Mode::Expanded
        } else if self.alert_since.is_none() && self.notice_at(now).is_some() {
            Mode::Notice
        } else if self.alert_since.is_some()
            || self.hud_at(now).is_some()
            || self.timer.is_some()
            || self.music_live(now)
        {
            Mode::Compact
        } else {
            Mode::Idle
        }
    }

    pub fn expanded(&self) -> bool {
        self.expanded
    }

    fn timer_mini(&self, now: Instant) -> Option<TimerMini> {
        self.timer.as_ref().map(|t| TimerMini { label: t.label(now), running: t.running() })
    }

    fn media_view(&self, m: &MediaInfo, compact: bool, now: Instant) -> View {
        let progress = m.position(now).map(|(pos, end)| {
            let frac = pos.as_secs_f32() / end.as_secs_f32().max(0.001);
            let left = end.saturating_sub(pos);
            (frac, format_clock(pos.as_secs()), format!("-{}", format_clock(left.as_secs())))
        });
        View::Media(MediaView {
            compact,
            app: m.app.clone(),
            title: m.title.clone(),
            artist: m.artist.clone(),
            art: m.art.clone(),
            accent: m.accent,
            playing: m.playing,
            progress,
            can_prev: m.can_prev,
            can_next: m.can_next,
            timer: self.timer_mini(now),
            t: now.saturating_duration_since(self.epoch).as_secs_f32(),
        })
    }

    fn timer_view(&self, t: &Timer, compact: bool, now: Instant) -> View {
        View::Timer {
            label: t.label(now),
            ring: t.ring(now),
            running: t.running(),
            stopwatch: t.is_stopwatch(),
            compact,
            media: self.media.is_some(),
        }
    }

    pub fn view(&self, now: Instant) -> View {
        if self.alert_since.is_some() {
            return View::Done { compact: !self.expanded };
        }
        if let (false, Some(n)) = (self.expanded, self.notice_at(now)) {
            return View::Notice(n.clone());
        }
        if let (false, Some(hud)) = (self.expanded, self.hud_at(now)) {
            return View::Hud(hud);
        }
        if self.expanded {
            return match (&self.media, &self.timer, self.focus) {
                (Some(m), _, Focus::Media) => self.media_view(m, false, now),
                (_, Some(t), _) => self.timer_view(t, false, now),
                _ => View::Picker { media: self.media.is_some() },
            };
        }
        match (&self.media, &self.timer) {
            (Some(m), _) if m.playing => self.media_view(m, true, now),
            (_, Some(t)) => self.timer_view(t, true, now),
            (Some(m), None) if self.music_live(now) => self.media_view(m, true, now),
            _ => self.resting(),
        }
    }

    /// Apply a user action. Returns a command for the media player, if any.
    pub fn handle(&mut self, action: Action, now: Instant) -> Option<MediaCommand> {
        match action {
            Action::Expand => {
                // A HUD gives way to the island underneath.
                self.hud = None;
                // Open on whatever the compact island was showing.
                self.focus = match self.view(now) {
                    View::Timer { .. } => Focus::Timer,
                    View::Media(_) => Focus::Media,
                    _ if self.media.is_some() => Focus::Media,
                    _ => Focus::Timer,
                };
                self.expanded = true;
            }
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
            Action::MediaToggle => {
                let m = self.media.as_mut()?;
                // Flip immediately for instant feedback; the next poll confirms.
                m.playing = !m.playing;
                self.paused_since = (!m.playing).then_some(now);
                return Some(MediaCommand::TogglePlayPause);
            }
            Action::MediaNext => return self.media.as_ref().map(|_| MediaCommand::Next),
            Action::MediaPrevious => return self.media.as_ref().map(|_| MediaCommand::Previous),
            Action::FocusMedia => self.focus = Focus::Media,
            Action::FocusTimer => self.focus = Focus::Timer,
            Action::DismissNotice | Action::OpenNotice => self.next_notice(now),
        }
        None
    }

    fn start(&mut self, timer: Timer) {
        self.timer = Some(timer);
        self.alert_since = None;
        self.expanded = false;
    }

    /// New state from the media worker (`None` = no media session).
    pub fn set_media(&mut self, info: Option<MediaInfo>, now: Instant) {
        let was_playing = self.music_playing();
        match &info {
            Some(m) if m.playing => self.paused_since = None,
            Some(_) if was_playing => self.paused_since = Some(now),
            Some(_) => {} // still paused (or first seen paused): keep the clock
            None => self.paused_since = None,
        }
        self.media = info;
    }

    /// "Time's up" waits for you; everything else collapses on its own.
    pub fn can_auto_collapse(&self) -> bool {
        self.alert_since.is_none()
    }

    /// Whether anything changes over time (so the clock must keep ticking).
    pub fn needs_tick(&self, now: Instant) -> bool {
        self.timer.is_some()
            || self.alert_since.is_some()
            || self.music_live(now)
            || self.hud_at(now).is_some()
            || self.notice.is_some()
            || !self.notices.is_empty()
    }

    /// Whether something is animating continuously (waveform, progress bar),
    /// so frames are needed at a smooth rate rather than a few per second.
    pub fn animating(&self) -> bool {
        self.music_playing() && self.alert_since.is_none()
    }

    pub fn tick(&mut self, now: Instant) -> Option<Event> {
        if self.hud.is_some_and(|(_, until)| now >= until) {
            self.hud = None;
        }
        // Next notification once the current one is done (and the island free).
        let expired = self.notice.as_ref().is_none_or(|(_, until)| now >= *until);
        if expired && (self.notice.is_some() || !self.notices.is_empty()) {
            self.next_notice(now);
        }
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
    use crate::sources::media::Timeline;

    const fn secs(s: u64) -> Duration {
        Duration::from_secs(s)
    }

    fn song(playing: bool) -> MediaInfo {
        MediaInfo {
            app: "Spotify".into(),
            title: "Song".into(),
            artist: "Artist".into(),
            playing,
            art: None,
            accent: None,
            timeline: Some(Timeline { position: secs(30), end: secs(200), sampled: Instant::now() }),
            can_prev: true,
            can_next: true,
        }
    }

    fn is_media(v: &View, compact: bool) -> bool {
        matches!(v, View::Media(m) if m.compact == compact)
    }

    #[test]
    fn idle_expands_to_picker() {
        let t0 = Instant::now();
        let mut i = Island::new(t0);
        assert_eq!((i.mode(t0), i.view(t0)), (Mode::Idle, View::Empty));
        i.handle(Action::Expand, t0);
        assert_eq!((i.mode(t0), i.view(t0)), (Mode::Expanded, View::Picker { media: false }));
        i.handle(Action::Collapse, t0);
        assert_eq!(i.mode(t0), Mode::Idle);
    }

    #[test]
    fn starting_a_timer_collapses_to_compact() {
        let t0 = Instant::now();
        let mut i = Island::new(t0);
        i.handle(Action::Expand, t0);
        i.handle(Action::StartTimer(300), t0);
        assert_eq!(i.mode(t0), Mode::Compact);
        match i.view(t0 + secs(1)) {
            View::Timer { label, compact, running, .. } => {
                assert_eq!(label, "4:59");
                assert!(compact && running);
            }
            v => panic!("unexpected {v:?}"),
        }
        assert!(i.needs_tick(t0));
    }

    #[test]
    fn finishing_alerts_until_dismissed() {
        let t0 = Instant::now();
        let mut i = Island::new(t0);
        i.handle(Action::StartTimer(10), t0);
        assert_eq!(i.tick(t0 + secs(5)), None);
        assert_eq!(i.tick(t0 + secs(10)), Some(Event::TimerFinished));
        assert_eq!(i.view(t0 + secs(10)), View::Done { compact: false });
        assert!(!i.can_auto_collapse());
        i.handle(Action::Dismiss, t0 + secs(12));
        assert_eq!((i.mode(t0 + secs(12)), i.view(t0 + secs(12))), (Mode::Idle, View::Empty));
        assert!(!i.needs_tick(t0 + secs(12)));
    }

    #[test]
    fn alert_times_out() {
        let t0 = Instant::now();
        let mut i = Island::new(t0);
        i.handle(Action::StartTimer(1), t0);
        i.tick(t0 + secs(1));
        let later = t0 + secs(1) + ALERT_TIMEOUT;
        i.tick(later);
        assert_eq!(i.mode(later), Mode::Idle);
    }

    #[test]
    fn add_minute_after_alert_restarts() {
        let t0 = Instant::now();
        let mut i = Island::new(t0);
        i.handle(Action::StartTimer(1), t0);
        i.tick(t0 + secs(1));
        i.handle(Action::AddMinute, t0 + secs(2));
        assert!(matches!(i.view(t0 + secs(2)), View::Timer { ref label, .. } if label == "1:00"));
        assert_eq!(i.mode(t0 + secs(2)), Mode::Compact);
    }

    #[test]
    fn pause_and_stop() {
        let t0 = Instant::now();
        let mut i = Island::new(t0);
        i.handle(Action::StartStopwatch, t0);
        i.handle(Action::Expand, t0);
        i.handle(Action::PauseResume, t0 + secs(3));
        assert!(matches!(i.view(t0 + secs(50)), View::Timer { ref label, running: false, stopwatch: true, .. } if label == "0:03"));
        i.handle(Action::Stop, t0 + secs(50));
        assert_eq!(i.mode(t0 + secs(50)), Mode::Idle);
    }

    #[test]
    fn playing_music_shows_compact_and_animates() {
        let t0 = Instant::now();
        let mut i = Island::new(t0);
        i.set_media(Some(song(true)), t0);
        assert_eq!(i.mode(t0), Mode::Compact);
        assert!(is_media(&i.view(t0), true));
        assert!(i.animating());
        i.handle(Action::Expand, t0);
        assert!(is_media(&i.view(t0), false));
    }

    #[test]
    fn paused_music_lingers_then_hides() {
        let t0 = Instant::now();
        let mut i = Island::new(t0);
        i.set_media(Some(song(true)), t0);
        i.set_media(Some(song(false)), t0 + secs(1));
        assert!(!i.animating());
        assert_eq!(i.mode(t0 + secs(10)), Mode::Compact);
        // Later polls of the same paused session don't restart the clock.
        i.set_media(Some(song(false)), t0 + secs(20));
        assert_eq!(i.mode(t0 + secs(1) + PAUSED_LINGER), Mode::Idle);
        // Still reachable from the expanded island.
        i.handle(Action::Expand, t0 + secs(60));
        assert!(is_media(&i.view(t0 + secs(60)), false));
    }

    #[test]
    fn music_found_paused_at_startup_stays_hidden() {
        let t0 = Instant::now();
        let mut i = Island::new(t0);
        i.set_media(Some(song(false)), t0);
        assert_eq!(i.mode(t0), Mode::Idle);
    }

    #[test]
    fn music_and_timer_share_the_compact_island() {
        let t0 = Instant::now();
        let mut i = Island::new(t0);
        i.handle(Action::StartTimer(300), t0);
        i.set_media(Some(song(true)), t0);
        match i.view(t0 + secs(1)) {
            View::Media(m) => assert_eq!(m.timer, Some(TimerMini { label: "4:59".into(), running: true })),
            v => panic!("unexpected {v:?}"),
        }
        // Pausing the music hands the compact island back to the timer.
        i.handle(Action::MediaToggle, t0 + secs(2));
        assert!(matches!(i.view(t0 + secs(2)), View::Timer { compact: true, media: true, .. }));
    }

    #[test]
    fn expanded_card_switches_between_music_and_timer() {
        let t0 = Instant::now();
        let mut i = Island::new(t0);
        i.set_media(Some(song(true)), t0);
        i.handle(Action::Expand, t0);
        i.handle(Action::FocusTimer, t0);
        assert_eq!(i.view(t0), View::Picker { media: true });
        i.handle(Action::StartTimer(60), t0);
        // Starting collapses; music still wins the compact view.
        assert!(is_media(&i.view(t0), true));
        i.handle(Action::Expand, t0);
        i.handle(Action::FocusTimer, t0);
        assert!(matches!(i.view(t0), View::Timer { compact: false, media: true, .. }));
        i.handle(Action::FocusMedia, t0);
        assert!(is_media(&i.view(t0), false));
    }

    #[test]
    fn media_commands() {
        let t0 = Instant::now();
        let mut i = Island::new(t0);
        assert_eq!(i.handle(Action::MediaToggle, t0), None); // no session
        i.set_media(Some(song(true)), t0);
        assert_eq!(i.handle(Action::MediaNext, t0), Some(MediaCommand::Next));
        assert_eq!(i.handle(Action::MediaPrevious, t0), Some(MediaCommand::Previous));
        assert_eq!(i.handle(Action::MediaToggle, t0), Some(MediaCommand::TogglePlayPause));
        // Optimistically paused right away.
        assert!(matches!(i.view(t0), View::Media(ref m) if !m.playing));
    }

    const VOL: Hud = Hud::Volume { level: 0.4, muted: false };

    #[test]
    fn hud_flashes_then_returns_to_idle() {
        let t0 = Instant::now();
        let mut i = Island::new(t0);
        i.show_hud(VOL, t0);
        assert_eq!((i.mode(t0), i.view(t0)), (Mode::Compact, View::Hud(VOL)));
        assert!(i.needs_tick(t0));
        let later = t0 + HUD_TIME;
        i.tick(later);
        assert_eq!((i.mode(later), i.view(later)), (Mode::Idle, View::Empty));
    }

    #[test]
    fn repeated_changes_keep_the_hud_up() {
        let t0 = Instant::now();
        let mut i = Island::new(t0);
        i.show_hud(VOL, t0);
        let louder = Hud::Volume { level: 0.5, muted: false };
        i.show_hud(louder, t0 + secs(1));
        assert_eq!(i.view(t0 + Duration::from_millis(2000)), View::Hud(louder));
    }

    #[test]
    fn hud_covers_music_then_music_returns() {
        let t0 = Instant::now();
        let mut i = Island::new(t0);
        i.set_media(Some(song(true)), t0);
        i.show_hud(VOL, t0);
        assert_eq!(i.view(t0), View::Hud(VOL));
        assert!(is_media(&i.view(t0 + HUD_TIME), true));
    }

    #[test]
    fn hud_never_interrupts_the_expanded_island() {
        let t0 = Instant::now();
        let mut i = Island::new(t0);
        i.handle(Action::Expand, t0);
        i.show_hud(VOL, t0);
        assert_eq!(i.view(t0), View::Picker { media: false });
        // And clicking a HUD opens the island underneath.
        let mut j = Island::new(t0);
        j.show_hud(VOL, t0);
        j.handle(Action::Expand, t0);
        assert_eq!(j.view(t0), View::Picker { media: false });
    }

    #[test]
    fn hud_kinds() {
        let battery = Hud::Battery { percent: 80, charging: true, low: false };
        assert!(View::Hud(VOL).same_kind(&View::Hud(Hud::Volume { level: 0.9, muted: true })));
        assert!(!View::Hud(VOL).same_kind(&View::Hud(battery)));
    }

    fn from(app: &str, title: &str) -> Notice {
        Notice {
            app: app.into(),
            aumid: app.into(),
            title: title.into(),
            body: "body".into(),
            icon: None,
            received: std::time::UNIX_EPOCH,
            count: 1,
        }
    }

    fn notice(title: &str) -> Notice {
        from("Chrome", title)
    }

    fn counted(n: Notice, count: u32) -> Notice {
        Notice { count, ..n }
    }

    #[test]
    fn a_fast_chat_updates_the_banner_in_place() {
        let t0 = Instant::now();
        let mut i = Island::new(t0);
        i.push_notice(from("Discord", "hi"), t0);
        let first = i.view(t0);
        // Messages 300 ms apart: each shows immediately, with a running count.
        for (k, text) in ["are you there?", "hello??", "ok call me"].iter().enumerate() {
            let t = t0 + Duration::from_millis(300 * (k as u64 + 1));
            i.push_notice(from("Discord", text), t);
            assert_eq!(i.current_notice(t), Some(counted(from("Discord", text), k as u32 + 2)));
        }
        // Same app: no crossfade between them.
        assert!(first.same_kind(&i.view(t0 + Duration::from_millis(900))));
        // The timer restarted with the last message.
        let last = t0 + Duration::from_millis(900);
        i.tick(last + NOTICE_TIME - Duration::from_millis(1));
        assert!(i.current_notice(last + NOTICE_TIME - Duration::from_millis(1)).is_some());
        // Nothing is left waiting behind it.
        i.tick(last + NOTICE_TIME);
        assert_eq!(i.current_notice(last + NOTICE_TIME), None);
    }

    #[test]
    fn another_app_takes_over_and_the_interrupted_one_returns() {
        let t0 = Instant::now();
        let mut i = Island::new(t0);
        i.push_notice(from("Discord", "hi"), t0);
        i.push_notice(from("Snipping Tool", "Screenshot copied"), t0 + secs(1));
        assert_eq!(i.current_notice(t0 + secs(1)), Some(from("Snipping Tool", "Screenshot copied")));
        assert!(!View::Notice(from("Discord", "hi")).same_kind(&i.view(t0 + secs(1))));
        i.handle(Action::DismissNotice, t0 + secs(2));
        assert_eq!(i.current_notice(t0 + secs(2)), Some(from("Discord", "hi")));
    }

    #[test]
    fn bursts_while_expanded_wait_as_one() {
        let t0 = Instant::now();
        let mut i = Island::new(t0);
        i.handle(Action::Expand, t0);
        for text in ["a", "b", "c"] {
            i.push_notice(from("Discord", text), t0);
        }
        i.push_notice(from("Brave", "video"), t0);
        i.handle(Action::Collapse, t0);
        i.tick(t0);
        // The Discord burst is one banner (newest text, count 3), then Brave.
        assert_eq!(i.current_notice(t0), Some(counted(from("Discord", "c"), 3)));
        i.handle(Action::DismissNotice, t0);
        assert_eq!(i.current_notice(t0), Some(from("Brave", "video")));
    }

    #[test]
    fn hovering_holds_the_notification() {
        let t0 = Instant::now();
        let mut i = Island::new(t0);
        i.push_notice(notice("hold"), t0);
        // Hovered just before it would expire: it stays.
        let late = t0 + NOTICE_TIME - Duration::from_millis(100);
        i.hold_notice(late);
        i.tick(t0 + NOTICE_TIME);
        assert_eq!(i.current_notice(t0 + NOTICE_TIME), Some(notice("hold")));
        // Then expires once no longer held.
        let gone = late + NOTICE_HOLD;
        i.tick(gone);
        assert_eq!(i.current_notice(gone), None);
    }

    #[test]
    fn opening_moves_on_like_dismiss() {
        let t0 = Instant::now();
        let mut i = Island::new(t0);
        i.push_notice(from("Chrome", "a"), t0);
        i.push_notice(from("Discord", "b"), t0);
        assert_eq!(i.handle(Action::OpenNotice, t0), None);
        assert_eq!(i.current_notice(t0), Some(from("Chrome", "a")));
    }

    #[test]
    fn notification_shows_then_returns_to_what_was_there() {
        let t0 = Instant::now();
        let mut i = Island::new(t0);
        i.set_media(Some(song(true)), t0);
        i.push_notice(notice("Hi"), t0);
        assert_eq!((i.mode(t0), i.view(t0)), (Mode::Notice, View::Notice(notice("Hi"))));
        let later = t0 + NOTICE_TIME;
        i.tick(later);
        assert!(is_media(&i.view(later), true));
        assert!(!i.needs_tick(later) || i.music_live(later));
    }

    #[test]
    fn interrupted_notifications_come_back_in_order() {
        let t0 = Instant::now();
        let mut i = Island::new(t0);
        for app in ["A", "B", "C"] {
            i.push_notice(from(app, "x"), t0);
        }
        // Newest first; each interrupted one returns, most recent first.
        assert_eq!(i.view(t0), View::Notice(from("C", "x")));
        i.handle(Action::DismissNotice, t0);
        assert_eq!(i.view(t0), View::Notice(from("B", "x")));
        let t1 = t0 + NOTICE_TIME;
        i.tick(t1);
        assert_eq!(i.view(t1), View::Notice(from("A", "x")));
    }

    #[test]
    fn notification_waits_while_expanded() {
        let t0 = Instant::now();
        let mut i = Island::new(t0);
        i.handle(Action::Expand, t0);
        i.push_notice(notice("later"), t0);
        assert_eq!(i.view(t0), View::Picker { media: false });
        i.handle(Action::Collapse, t0 + secs(1));
        i.tick(t0 + secs(1));
        assert_eq!(i.view(t0 + secs(1)), View::Notice(notice("later")));
    }

    #[test]
    fn notification_beats_hud_but_not_times_up() {
        let t0 = Instant::now();
        let mut i = Island::new(t0);
        i.show_hud(VOL, t0);
        i.push_notice(notice("n"), t0);
        assert_eq!(i.view(t0), View::Notice(notice("n")));
        let mut j = Island::new(t0);
        j.handle(Action::StartTimer(1), t0);
        j.tick(t0 + secs(1));
        j.handle(Action::Collapse, t0 + secs(1));
        j.push_notice(notice("n"), t0 + secs(1));
        assert_eq!(j.view(t0 + secs(1)), View::Done { compact: true });
    }

    #[test]
    fn resting_island_shows_the_clock() {
        let t0 = Instant::now();
        let mut i = Island::new(t0);
        assert_eq!(i.view(t0), View::Empty);
        i.set_clock(Some(("Mon 7 Dec".into(), "11:24".into())));
        assert_eq!(i.view(t0), View::Clock { date: "Mon 7 Dec".into(), time: "11:24".into() });
        assert_eq!(i.mode(t0), Mode::Idle);
        // A new minute updates in place, without a crossfade.
        assert!(i.view(t0).same_kind(&View::Clock { date: "Mon 7 Dec".into(), time: "11:25".into() }));
        // Anything live takes over, and the clock comes back after.
        i.handle(Action::StartTimer(1), t0);
        assert!(matches!(i.view(t0), View::Timer { .. }));
        i.handle(Action::Stop, t0);
        assert!(matches!(i.view(t0), View::Clock { .. }));
    }

    #[test]
    fn same_kind_ignores_numbers() {
        let a = View::Timer { label: "1:00".into(), ring: 1.0, running: true, stopwatch: false, compact: true, media: false };
        let b = View::Timer { label: "0:59".into(), ring: 0.9, running: false, stopwatch: false, compact: true, media: false };
        let c = View::Timer { label: "0:59".into(), ring: 0.9, running: true, stopwatch: false, compact: false, media: false };
        assert!(a.same_kind(&b));
        assert!(!a.same_kind(&c));
        assert!(!View::Empty.same_kind(&View::Picker { media: false }));
    }
}
