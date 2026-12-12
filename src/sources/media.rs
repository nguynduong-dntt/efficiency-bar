//! Now playing: reads Windows' media sessions (the same source as the volume
//! flyout's media controls), so it works with Spotify, Chrome, Edge, Firefox
//! and any app that registers with System Media Transport Controls.
//!
//! The WinRT calls block, so they run on a worker thread that polls every
//! 500 ms, sends meaningful changes to the UI thread over a channel, and
//! executes play/pause/skip commands sent back the other way.

use crate::theme::color::{Rgba, WHITE};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tiny_skia::{IntSize, Pixmap};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionMediaProperties as Properties,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Storage::Streams::{DataReader, IRandomAccessStreamWithContentType};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};

/// Album art is decoded once per track at this size (square, center-cropped).
const ART_PX: u32 = 160;
const POLL: Duration = Duration::from_millis(500);
/// How long after a command to re-read state (apps react asynchronously).
const AFTER_COMMAND: Duration = Duration::from_millis(150);
/// Give up re-fetching missing art after this many polls of the same track
/// (browsers often publish the thumbnail a moment after the title).
const ART_RETRIES: u32 = 6;

/// Decoded album art, shared cheaply between threads and frames.
#[derive(Clone)]
pub struct Art(pub Arc<Pixmap>);

impl PartialEq for Art {
    fn eq(&self, other: &Art) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl std::fmt::Debug for Art {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Art({}x{})", self.0.width(), self.0.height())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Timeline {
    pub position: Duration,
    pub end: Duration,
    /// When `position` was true.
    pub sampled: Instant,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MediaInfo {
    /// Friendly source app name ("Spotify", "Chrome", …).
    pub app: String,
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub art: Option<Art>,
    /// A vivid color taken from the album art.
    pub accent: Option<Rgba>,
    pub timeline: Option<Timeline>,
    pub can_prev: bool,
    pub can_next: bool,
}

impl MediaInfo {
    /// Current (position, length), extrapolated while playing.
    pub fn position(&self, now: Instant) -> Option<(Duration, Duration)> {
        let t = self.timeline.as_ref()?;
        if t.end.is_zero() {
            return None;
        }
        let mut pos = t.position;
        if self.playing {
            pos += now.saturating_duration_since(t.sampled);
        }
        Some((pos.min(t.end), t.end))
    }

    /// Whether this differs from `old` in a way worth redrawing for. The
    /// timeline advancing as predicted doesn't count; a seek does.
    pub fn differs(&self, old: &MediaInfo, now: Instant) -> bool {
        let fields = self.app != old.app
            || self.title != old.title
            || self.artist != old.artist
            || self.playing != old.playing
            || self.art != old.art
            || self.can_prev != old.can_prev
            || self.can_next != old.can_next;
        let timeline = match (self.position(now), old.position(now)) {
            (Some((a, ea)), Some((b, eb))) => ea != eb || a.abs_diff(b) > Duration::from_millis(1500),
            (None, None) => false,
            _ => true,
        };
        fields || timeline
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaCommand {
    TogglePlayPause,
    Next,
    Previous,
}

pub struct MediaHandle {
    commands: Sender<MediaCommand>,
}

impl MediaHandle {
    pub fn send(&self, command: MediaCommand) {
        let _ = self.commands.send(command);
    }
}

/// Start the worker. `notify` is called (on the worker thread) after each
/// update is queued, to wake the UI thread.
pub fn spawn(notify: impl Fn() + Send + 'static) -> (MediaHandle, Receiver<Option<MediaInfo>>) {
    let (cmd_tx, cmd_rx) = mpsc::channel();
    let (info_tx, info_rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("island-media".into())
        .spawn(move || worker(cmd_rx, info_tx, notify))
        .expect("spawn media thread");
    (MediaHandle { commands: cmd_tx }, info_rx)
}

/// Art for the current track, keyed by app+title+artist.
#[derive(Default)]
struct ArtCache {
    key: String,
    art: Option<(Art, Rgba)>,
    attempts: u32,
}

fn worker(commands: Receiver<MediaCommand>, out: Sender<Option<MediaInfo>>, notify: impl Fn()) {
    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
    }
    let manager = match Manager::RequestAsync().and_then(|op| op.get()) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("island: media sessions unavailable: {e}");
            return;
        }
    };
    let mut last: Option<MediaInfo> = None;
    let mut cache = ArtCache::default();
    let mut wait = Duration::ZERO;

    loop {
        match commands.recv_timeout(wait) {
            Ok(command) => {
                if let Some(session) = pick_session(&manager) {
                    run_command(&session, command);
                }
                wait = AFTER_COMMAND;
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => wait = POLL,
        }

        let info = pick_session(&manager).and_then(|s| read_info(&s, &mut cache).ok());
        let now = Instant::now();
        let changed = match (&info, &last) {
            (Some(new), Some(old)) => new.differs(old, now),
            (None, None) => false,
            _ => true,
        };
        if changed {
            if out.send(info.clone()).is_err() {
                return;
            }
            notify();
            last = info;
        }
    }
}

fn is_playing(s: &Session) -> bool {
    s.GetPlaybackInfo().and_then(|p| p.PlaybackStatus()).is_ok_and(|st| st == Status::Playing)
}

/// Windows' "current" session, unless another one is the one actually playing.
fn pick_session(manager: &Manager) -> Option<Session> {
    let current = manager.GetCurrentSession().ok();
    if current.as_ref().is_some_and(is_playing) {
        return current;
    }
    if let Ok(sessions) = manager.GetSessions() {
        if let Some(playing) = sessions.into_iter().find(is_playing) {
            return Some(playing);
        }
    }
    current
}

fn run_command(s: &Session, command: MediaCommand) {
    let result = match command {
        MediaCommand::TogglePlayPause => s.TryTogglePlayPauseAsync().and_then(|op| op.get()),
        MediaCommand::Next => s.TrySkipNextAsync().and_then(|op| op.get()),
        MediaCommand::Previous => s.TrySkipPreviousAsync().and_then(|op| op.get()),
    };
    if let Err(e) = result {
        eprintln!("island: media command {command:?} failed: {e}");
    }
}

fn read_info(s: &Session, cache: &mut ArtCache) -> windows::core::Result<MediaInfo> {
    let app_id = s.SourceAppUserModelId()?.to_string();
    let props = s.TryGetMediaPropertiesAsync()?.get()?;
    let title = props.Title()?.to_string();
    let artist = props.Artist()?.to_string();
    let playback = s.GetPlaybackInfo()?;
    let playing = playback.PlaybackStatus()? == Status::Playing;
    let (can_prev, can_next) = match playback.Controls() {
        Ok(c) => (c.IsPreviousEnabled().unwrap_or(false), c.IsNextEnabled().unwrap_or(false)),
        Err(_) => (false, false),
    };

    let key = format!("{app_id}\u{1}{title}\u{1}{artist}");
    if cache.key != key {
        *cache = ArtCache { key, art: None, attempts: 0 };
    }
    if cache.art.is_none() && cache.attempts < ART_RETRIES {
        cache.attempts += 1;
        cache.art = site_art(&app_id, &title, &artist).or_else(|| load_art(&props));
    }

    Ok(MediaInfo {
        app: friendly_app_name(&app_id),
        title,
        artist,
        playing,
        art: cache.art.as_ref().map(|(a, _)| a.clone()),
        accent: cache.art.as_ref().map(|(_, c)| *c),
        timeline: read_timeline(s, playing),
        can_prev,
        can_next,
    })
}

/// 100 ns ticks since 1601 (Windows FILETIME), for comparing with WinRT DateTime.
fn filetime_now() -> i64 {
    const UNIX_TO_FILETIME: i64 = 116_444_736_000_000_000;
    let since_unix = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    (since_unix.as_nanos() / 100) as i64 + UNIX_TO_FILETIME
}

fn ticks(t: i64) -> Duration {
    Duration::from_nanos(t.max(0) as u64 * 100)
}

fn read_timeline(s: &Session, playing: bool) -> Option<Timeline> {
    let tl = s.GetTimelineProperties().ok()?;
    let start = tl.StartTime().ok()?.Duration;
    let end = ticks(tl.EndTime().ok()?.Duration - start);
    if end.is_zero() {
        return None;
    }
    let mut position = ticks(tl.Position().ok()?.Duration - start);
    // Apps report position only now and then; account for time since.
    if playing {
        let updated = tl.LastUpdatedTime().ok()?.UniversalTime;
        position += ticks(filetime_now() - updated);
    }
    Some(Timeline { position: position.min(end), end, sampled: Instant::now() })
}

/// A page with no media info of its own (a Facebook video) reaches Windows
/// as just its page title, with no artist, and the browser's logo as art.
/// Show the site's icon instead, when the browser's history and favicons
/// have it. Pages that do describe their media (YouTube) keep their art.
fn site_art(app_id: &str, title: &str, artist: &str) -> Option<(Art, Rgba)> {
    if !artist.trim().is_empty() || !super::site_icons::is_browser(app_id) {
        return None;
    }
    super::site_icons::for_title(app_id, title)
}

fn load_art(props: &Properties) -> Option<(Art, Rgba)> {
    decode_stream(&props.Thumbnail().ok()?.OpenReadAsync().ok()?.get().ok()?)
}

/// Read and decode an image stream (album art, app logos) into square art
/// plus an accent color.
pub fn decode_stream(stream: &IRandomAccessStreamWithContentType) -> Option<(Art, Rgba)> {
    let size = stream.Size().ok()?;
    if size == 0 || size > 16 * 1024 * 1024 {
        return None;
    }
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0).ok()?).ok()?;
    reader.LoadAsync(size as u32).ok()?.get().ok()?;
    let mut bytes = vec![0u8; size as usize];
    reader.ReadBytes(&mut bytes).ok()?;
    decode_bytes(&bytes)
}

/// Decode an image file's bytes (PNG, JPEG, WebP, BMP) into square art plus
/// an accent color.
pub fn decode_bytes(bytes: &[u8]) -> Option<(Art, Rgba)> {
    let img = image::load_from_memory(bytes).ok()?;
    let img = img.resize_to_fill(ART_PX, ART_PX, image::imageops::FilterType::Triangle).to_rgba8();
    let accent = accent_from(average(&img));
    let mut data = img.into_raw();
    for px in data.chunks_exact_mut(4) {
        let a = px[3] as u16;
        for c in &mut px[..3] {
            *c = (*c as u16 * a / 255) as u8;
        }
    }
    let pixmap = Pixmap::from_vec(data, IntSize::from_wh(ART_PX, ART_PX)?)?;
    Some((Art(Arc::new(pixmap)), accent))
}

fn average(img: &image::RgbaImage) -> Rgba {
    let (mut r, mut g, mut b, mut n) = (0u64, 0u64, 0u64, 0u64);
    for p in img.pixels() {
        r += p[0] as u64;
        g += p[1] as u64;
        b += p[2] as u64;
        n += 1;
    }
    let n = n.max(1);
    Rgba::rgb((r / n) as u8, (g / n) as u8, (b / n) as u8)
}

/// Turn an album's average color into a lively accent: push it away from
/// gray, and lift very dark colors so they show on a dark island.
pub fn accent_from(avg: Rgba) -> Rgba {
    let gray = (avg.r as f32 + avg.g as f32 + avg.b as f32) / 3.0;
    let boost = |c: u8| (gray + (c as f32 - gray) * 1.8).clamp(0.0, 255.0).round() as u8;
    let vivid = Rgba::rgb(boost(avg.r), boost(avg.g), boost(avg.b));
    let lum = vivid.luminance();
    if lum < 0.18 { vivid.mix(WHITE, (0.18 - lum) / 0.18 * 0.55) } else { vivid }
}

/// "Spotify.exe" → "Spotify", "MSEdge" → "Edge", Firefox's opaque AUMID →
/// "Firefox", "Some.App_8wekyb3d8bbwe!App" → "Some App".
pub fn friendly_app_name(aumid: &str) -> String {
    let lower = aumid.to_ascii_lowercase();
    let known = [
        ("spotify", "Spotify"),
        ("msedge", "Edge"),
        ("chrome", "Chrome"),
        ("firefox", "Firefox"),
        ("308046b0af4a39cb", "Firefox"),
        ("brave", "Brave"),
        ("opera", "Opera"),
        ("vivaldi", "Vivaldi"),
        ("zunemusic", "Media Player"),
        ("vlc", "VLC"),
        ("applemusic", "Apple Music"),
        ("tidal", "TIDAL"),
        ("deezer", "Deezer"),
    ];
    if let Some((_, name)) = known.iter().find(|(needle, _)| lower.contains(needle)) {
        return name.to_string();
    }
    // Packaged app ids look like "Publisher.App_hash!Entry"; exes like "app.exe".
    let base = aumid.split('!').next().unwrap_or(aumid);
    let base = base.split('_').next().unwrap_or(base);
    let base = base.strip_suffix(".exe").or_else(|| base.strip_suffix(".EXE")).unwrap_or(base);
    let base = base.rsplit(['\\', '/']).next().unwrap_or(base);
    let name = base.rsplit('.').next().unwrap_or(base);
    if name.is_empty() { "Media".to_string() } else { name.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(playing: bool, pos: u64, sampled: Instant) -> MediaInfo {
        MediaInfo {
            app: "Spotify".into(),
            title: "Song".into(),
            artist: "Artist".into(),
            playing,
            art: None,
            accent: None,
            timeline: Some(Timeline { position: Duration::from_secs(pos), end: Duration::from_secs(200), sampled }),
            can_prev: true,
            can_next: true,
        }
    }

    #[test]
    fn friendly_names() {
        assert_eq!(friendly_app_name("Spotify.exe"), "Spotify");
        assert_eq!(friendly_app_name("MSEdge"), "Edge");
        assert_eq!(friendly_app_name("Chrome"), "Chrome");
        assert_eq!(friendly_app_name("308046B0AF4A39CB"), "Firefox");
        assert_eq!(friendly_app_name("Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"), "Media Player");
        assert_eq!(friendly_app_name("Contoso.Player_abc123!App"), "Player");
        assert_eq!(friendly_app_name("C:\\Tools\\foobar2000.exe"), "foobar2000");
        assert_eq!(friendly_app_name(""), "Media");
    }

    #[test]
    fn position_extrapolates_only_while_playing() {
        let t0 = Instant::now();
        let later = t0 + Duration::from_secs(10);
        assert_eq!(info(true, 50, t0).position(later), Some((Duration::from_secs(60), Duration::from_secs(200))));
        assert_eq!(info(false, 50, t0).position(later), Some((Duration::from_secs(50), Duration::from_secs(200))));
        // Never runs past the end.
        assert_eq!(info(true, 195, t0).position(later).unwrap().0, Duration::from_secs(200));
    }

    #[test]
    fn predicted_progress_is_not_a_change_but_a_seek_is() {
        let t0 = Instant::now();
        let now = t0 + Duration::from_secs(5);
        let old = info(true, 50, t0);
        let same = info(true, 55, now); // exactly where we predicted
        let seeked = info(true, 120, now);
        assert!(!same.differs(&old, now));
        assert!(seeked.differs(&old, now));
        let mut paused = same.clone();
        paused.playing = false;
        assert!(paused.differs(&old, now));
    }

    #[test]
    fn accent_is_vivid_and_visible() {
        // Near-black art still yields a visible accent on a dark island.
        assert!(accent_from(Rgba::rgb(10, 12, 20)).luminance() > 0.1);
        // A muted red becomes more saturated, keeping its hue.
        let a = accent_from(Rgba::rgb(150, 90, 90));
        assert!(a.r > 150 && a.g < 90 && a.b < 90);
        // Gray stays gray.
        let g = accent_from(Rgba::rgb(128, 128, 128));
        assert!(g.r == g.g && g.g == g.b);
    }
}
