//! Content layout: turns a `View` into positioned elements, in island-local
//! DIPs (0,0 = the island's top-left). Drawing and click hit-testing both use
//! the same element list, so what you see is exactly what you can click.

use crate::island::state::{Action, AlarmEdit, AlarmRow, Hud, MediaView, PickerView, Tab, View};
use crate::sources::media::Art;
use crate::sources::notifications::Notice;
use crate::theme::Palette;
use crate::theme::color::{BLACK, Rgba};

/// Timer orange, as on iOS; a darker shade for light surfaces.
const ORANGE: Rgba = Rgba::rgb(255, 159, 10);
const DEEP_ORANGE: Rgba = Rgba::rgb(196, 86, 0);
/// Battery charging green and low-battery red, bright and deep variants.
const GREEN: Rgba = Rgba::rgb(48, 209, 88);
const DEEP_GREEN: Rgba = Rgba::rgb(16, 124, 16);
const RED: Rgba = Rgba::rgb(255, 69, 58);
const DEEP_RED: Rgba = Rgba::rgb(196, 43, 28);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct R {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl R {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Glyph {
    Play,
    Pause,
    Close,
    Previous,
    Next,
    /// A speaker with 0–2 sound waves.
    Speaker { waves: u8 },
    SpeakerMuted,
    /// A battery outline filled to `percent`.
    Battery { percent: u8 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, PartialEq)]
pub enum El {
    /// Text whose line box is vertically centered on `cy`; `x` is the left
    /// edge, center or right edge depending on `align`. Truncated with "…"
    /// past `max_w`.
    Text { x: f32, cy: f32, size: f32, weight: u16, text: String, color: Rgba, align: Align, max_w: Option<f32> },
    /// A progress ring starting at 12 o'clock, filling clockwise.
    Ring { cx: f32, cy: f32, r: f32, width: f32, progress: f32, color: Rgba, track: Rgba },
    /// A clickable button: a circle if square, otherwise a rounded chip.
    Button { rect: R, fill: Rgba, label: Option<String>, glyph: Option<Glyph>, fg: Rgba, action: Action },
    /// Album art (or a placeholder tile when there is none).
    Image { rect: R, art: Option<Art>, radius: f32, placeholder: Rgba },
    /// Animated "now playing" bars; `x` is the left edge, `h` the max height.
    Bars { x: f32, cy: f32, h: f32, t: f32, playing: bool, color: Rgba },
    /// A horizontal progress bar.
    Progress { rect: R, frac: f32, color: Rgba, track: Rgba },
    /// A standalone icon; `s` is its half-size.
    Icon { cx: f32, cy: f32, s: f32, glyph: Glyph, color: Rgba },
    /// Color picker: saturation (left→right) × brightness (top→bottom) at `hue`.
    SvSquare { rect: R, hue: f32 },
    /// Color picker: the hue spectrum, left to right.
    HueBar { rect: R },
    /// Color picker: transparent → `color`, over a checkerboard.
    AlphaBar { rect: R, color: Rgba },
    /// A rounded outline (focus ring).
    Outline { rect: R, radius: f32, width: f32, color: Rgba },
}

/// Width of the `Bars` element.
pub const BARS_W: f32 = 4.0 * 3.0 + 3.0 * 2.5;

const PAD: f32 = 18.0;
const ICON_BUTTON: f32 = 44.0;
const CHIP_H: f32 = 30.0;
/// Spacing between grouped buttons.
const GRID_GAP: f32 = 8.0;

struct Colors {
    fg: Rgba,
    dim: Rgba,
    chip: Rgba,
    orange: Rgba,
    light_surface: bool,
}

impl Colors {
    fn new(p: &Palette) -> Colors {
        let light_surface = p.text.luminance() < 0.5;
        Colors {
            fg: p.text,
            dim: p.text.with_alpha(150),
            chip: p.text.with_alpha(26),
            orange: if light_surface { DEEP_ORANGE } else { ORANGE },
            light_surface,
        }
    }

    /// The album's accent, darkened if needed to read on a light surface.
    fn music_accent(&self, art_accent: Option<Rgba>) -> Rgba {
        let a = art_accent.unwrap_or(self.fg);
        if self.light_surface && a.luminance() > 0.35 { a.mix(BLACK, 0.45) } else { a }
    }
}

fn text(x: f32, cy: f32, size: f32, weight: u16, s: &str, color: Rgba, align: Align) -> El {
    El::Text { x, cy, size, weight, text: s.to_string(), color, align, max_w: None }
}

fn clipped(x: f32, cy: f32, size: f32, weight: u16, s: &str, color: Rgba, max_w: f32) -> El {
    El::Text { x, cy, size, weight, text: s.to_string(), color, align: Align::Left, max_w: Some(max_w.max(0.0)) }
}

fn chip(c: &Colors, x: f32, y: f32, w: f32, label: &str, action: Action) -> El {
    El::Button { rect: R { x, y, w, h: CHIP_H }, fill: c.chip, label: Some(label.to_string()), glyph: None, fg: c.fg, action }
}

fn round_button(x: f32, cy: f32, d: f32, fill: Rgba, glyph: Glyph, fg: Rgba, action: Action) -> El {
    El::Button { rect: R { x, y: cy - d / 2.0, w: d, h: d }, fill, label: None, glyph: Some(glyph), fg, action }
}

/// A labelled button of any size; `on` gives it the accent (selected) look.
fn button(c: &Colors, r: R, label: &str, on: bool, action: Action) -> El {
    let (fill, fg) = if on { (c.orange.with_alpha(55), c.orange) } else { (c.chip, c.fg) };
    El::Button { rect: r, fill, label: Some(label.to_string()), glyph: None, fg, action }
}

/// Top of the content below the tab row.
const TAB_Y: f32 = 14.0;
const CONTENT_Y: f32 = TAB_Y + CHIP_H + 10.0;
/// Alarm list rows.
const ROW_H: f32 = 26.0;
const ROW_STEP: f32 = 30.0;

/// The Alarm / Timer / Stopwatch tools: a row of three tabs, then the tab.
fn picker_layout(p: &PickerView, c: &Colors, w: f32) -> Vec<El> {
    let gap = GRID_GAP;
    // With music, a small ♪ square after the tabs goes back to the player.
    let music = if p.media { CHIP_H + gap } else { 0.0 };
    let tab_w = (w - 2.0 * PAD - music - 2.0 * gap) / 3.0;
    let mut els = Vec::new();
    for (i, (tab, label)) in [(Tab::Alarm, "Alarm"), (Tab::Timer, "Timer"), (Tab::Stopwatch, "Stopwatch")].into_iter().enumerate() {
        let r = R { x: PAD + i as f32 * (tab_w + gap), y: TAB_Y, w: tab_w, h: CHIP_H };
        els.push(button(c, r, label, p.tab == tab, Action::ShowTab(tab)));
    }
    if p.media {
        let r = R { x: w - PAD - CHIP_H, y: TAB_Y, w: CHIP_H, h: CHIP_H };
        els.push(button(c, r, "♪", false, Action::FocusMedia));
    }
    match (p.tab, &p.editing) {
        (Tab::Timer, _) => timer_tab(p.custom_min, c, w, &mut els),
        (Tab::Stopwatch, _) => {
            els.push(text(PAD - 2.0, CONTENT_Y + 30.0, 40.0, 400, "0:00", c.dim, Align::Left));
            let r = R { x: w - PAD - 110.0, y: CONTENT_Y + 15.0, w: 110.0, h: CHIP_H };
            els.push(button(c, r, "Start", true, Action::StartStopwatch));
        }
        (Tab::Alarm, Some(edit)) => alarm_editor(edit, c, w, &mut els),
        (Tab::Alarm, None) => alarm_list(&p.alarms, c, w, &mut els),
    }
    els
}

/// Presets, then a custom length: − 10 min +  …  Start.
fn timer_tab(custom_min: u32, c: &Colors, w: f32, els: &mut Vec<El>) {
    let gap = GRID_GAP;
    let cw = (w - 2.0 * PAD - 3.0 * gap) / 4.0;
    for (i, (label, secs)) in [("1 min", 60), ("5 min", 300), ("15 min", 900), ("25 min", 1500)].into_iter().enumerate() {
        els.push(chip(c, PAD + i as f32 * (cw + gap), CONTENT_Y, cw, label, Action::StartTimer(secs)));
    }
    let y = CONTENT_Y + CHIP_H + gap;
    els.push(button(c, R { x: PAD, y, w: CHIP_H, h: CHIP_H }, "−", false, Action::CustomLess));
    let label_x = PAD + CHIP_H + 50.0;
    els.push(text(label_x, y + CHIP_H / 2.0, 15.0, 600, &format!("{custom_min} min"), c.fg, Align::Center));
    els.push(button(c, R { x: PAD + CHIP_H + 100.0, y, w: CHIP_H, h: CHIP_H }, "+", false, Action::CustomMore));
    els.push(button(c, R { x: w - PAD - 90.0, y, w: 90.0, h: CHIP_H }, "Start", true, Action::StartCustom));
}

/// Up to three alarms (time, Once/Daily, On/Off, ✕), then "+ New alarm".
fn alarm_list(rows: &[AlarmRow], c: &Colors, w: f32, els: &mut Vec<El>) {
    let small = |x: f32, y: f32, bw: f32| R { x, y, w: bw, h: ROW_H };
    for (i, row) in rows.iter().enumerate().take(crate::alarms::MAX_ALARMS) {
        let y = CONTENT_Y + i as f32 * ROW_STEP;
        let del_x = w - PAD - ROW_H;
        let on_x = del_x - 6.0 - 52.0;
        let rep_x = on_x - 6.0 - 64.0;
        els.push(text(PAD, y + ROW_H / 2.0, 16.0, 600, &row.time, if row.on { c.fg } else { c.dim }, Align::Left));
        els.push(button(c, small(rep_x, y, 64.0), if row.daily { "Daily" } else { "Once" }, false, Action::AlarmRepeatAt(i)));
        els.push(button(c, small(on_x, y, 52.0), if row.on { "On" } else { "Off" }, row.on, Action::AlarmToggle(i)));
        els.push(El::Button {
            rect: small(del_x, y, ROW_H),
            fill: c.chip,
            label: None,
            glyph: Some(Glyph::Close),
            fg: c.fg,
            action: Action::AlarmDelete(i),
        });
    }
    if rows.len() < crate::alarms::MAX_ALARMS {
        let y = CONTENT_Y + rows.len() as f32 * ROW_STEP;
        els.push(button(c, small(PAD, y, 120.0), "+ New alarm", false, Action::AlarmNew));
    }
}

/// Setting a new alarm: −1h +1h  7:30 AM  −5m +5m, then Once/Daily, Cancel, Save.
fn alarm_editor(edit: &AlarmEdit, c: &Colors, w: f32, els: &mut Vec<El>) {
    let bw = 44.0;
    let y = CONTENT_Y + 4.0;
    let r = |x: f32| R { x, y, w: bw, h: CHIP_H };
    els.push(button(c, r(PAD), "−1h", false, Action::AlarmHour(-1)));
    els.push(button(c, r(PAD + bw + 6.0), "+1h", false, Action::AlarmHour(1)));
    els.push(text(w / 2.0, y + CHIP_H / 2.0, 24.0, 600, &edit.time, c.fg, Align::Center));
    els.push(button(c, r(w - PAD - 2.0 * bw - 6.0), "−5m", false, Action::AlarmMinute(-5)));
    els.push(button(c, r(w - PAD - bw), "+5m", false, Action::AlarmMinute(5)));
    let y2 = y + CHIP_H + 18.0;
    let r2 = |x: f32, bw: f32| R { x, y: y2, w: bw, h: CHIP_H };
    els.push(button(c, r2(PAD, 90.0), if edit.daily { "Daily" } else { "Once" }, edit.daily, Action::AlarmRepeat));
    els.push(button(c, r2(w - PAD - 80.0 - 8.0 - 80.0, 80.0), "Cancel", false, Action::AlarmCancel));
    els.push(button(c, r2(w - PAD - 80.0, 80.0), "Save", true, Action::AlarmSave));
}

pub fn layout(view: &View, w: f32, h: f32, p: &Palette) -> Vec<El> {
    let c = Colors::new(p);
    let compact_ring = |progress, color| {
        let d = (h - 14.0).max(8.0);
        El::Ring { cx: 12.0 + d / 2.0, cy: h / 2.0, r: d / 2.0, width: 3.0, progress, color, track: c.orange.with_alpha(45) }
    };

    match view {
        View::Empty => vec![],

        View::Clock { date, time } => vec![
            text(16.0, h / 2.0, 14.0, 500, date, c.dim, Align::Left),
            text(w - 16.0, h / 2.0, 15.0, 600, time, c.fg, Align::Right),
        ],

        View::Timer { label, ring, running, compact: true, .. } => {
            let color = if *running { c.orange } else { c.dim };
            vec![compact_ring(*ring, color), text(w - 14.0, h / 2.0, 15.0, 600, label, color, Align::Right)]
        }

        View::Done { compact: true, alarm } => vec![
            compact_ring(1.0, c.orange),
            text(w - 14.0, h / 2.0, 15.0, 600, if alarm.is_some() { "Alarm" } else { "Done" }, c.orange, Align::Right),
        ],

        View::Timer { label, running, stopwatch, compact: false, media, .. } => {
            // Right column: Pause + Stop side by side. With music, "Now playing"
            // spans their full width underneath, bottom-aligned with "+1 min".
            let pair_w = 2.0 * ICON_BUTTON + GRID_GAP;
            let left = w - PAD - pair_w;
            let buttons_cy = if *media { h - PAD - CHIP_H - GRID_GAP - ICON_BUTTON / 2.0 } else { h / 2.0 };
            let mut els = vec![
                text(PAD, PAD + 8.0, 13.0, 400, if *stopwatch { "Stopwatch" } else { "Timer" }, c.dim, Align::Left),
                text(PAD - 2.0, h / 2.0, 44.0, 400, label, c.fg, Align::Left),
                round_button(
                    left,
                    buttons_cy,
                    ICON_BUTTON,
                    c.orange.with_alpha(55),
                    if *running { Glyph::Pause } else { Glyph::Play },
                    c.orange,
                    Action::PauseResume,
                ),
                round_button(left + ICON_BUTTON + GRID_GAP, buttons_cy, ICON_BUTTON, c.chip, Glyph::Close, c.fg, Action::Stop),
            ];
            if !*stopwatch {
                els.push(chip(&c, PAD, h - PAD - CHIP_H, 76.0, "+1 min", Action::AddMinute));
            }
            if *media {
                els.push(chip(&c, left, h - PAD - CHIP_H, pair_w, "Now playing", Action::FocusMedia));
            }
            els
        }

        View::Done { compact: false, alarm: None } => vec![
            text(PAD, PAD + 8.0, 13.0, 400, "Timer", c.dim, Align::Left),
            text(PAD - 1.0, h / 2.0 - 2.0, 34.0, 600, "Time's up", c.orange, Align::Left),
            chip(&c, PAD, h - PAD - CHIP_H, 86.0, "Dismiss", Action::Dismiss),
            chip(&c, PAD + 86.0 + 8.0, h - PAD - CHIP_H, 76.0, "+1 min", Action::AddMinute),
        ],

        View::Done { compact: false, alarm: Some(time) } => vec![
            text(PAD, PAD + 8.0, 13.0, 400, "Alarm", c.dim, Align::Left),
            text(PAD - 1.0, h / 2.0 - 2.0, 34.0, 600, time, c.orange, Align::Left),
            button(&c, R { x: PAD, y: h - PAD - CHIP_H, w: 86.0, h: CHIP_H }, "Dismiss", false, Action::Dismiss),
            button(&c, R { x: PAD + 86.0 + 8.0, y: h - PAD - CHIP_H, w: 110.0, h: CHIP_H }, "Snooze 5 min", true, Action::Snooze),
        ],

        View::Picker(p) => picker_layout(p, &c, w),

        View::Media(m) if m.compact => media_compact(m, &c, w, h),
        View::Media(m) => media_card(m, &c, w, h),
        View::Hud(hud) => hud_layout(hud, &c, w, h),
        View::Notice(n) => notice_layout(n, &c, w, h),
    }
}

/// App icon, app name, title and one line of body, with a Dismiss button.
/// Clicking anywhere else opens the app that sent it.
fn notice_layout(n: &Notice, c: &Colors, w: f32, h: f32) -> Vec<El> {
    let icon = 40.0;
    let left = 14.0;
    let tx = left + icon + 12.0;
    let dismiss_w = 76.0;
    let text_w = w - tx - 14.0 - dismiss_w - 10.0;
    let cy = h / 2.0;
    let mut els = vec![
        // An invisible full-size button: the rest of the banner opens the app.
        El::Button {
            rect: R { x: 0.0, y: 0.0, w, h },
            fill: Rgba::rgb(0, 0, 0).with_alpha(0),
            label: None,
            glyph: None,
            fg: c.fg,
            action: Action::OpenNotice,
        },
        El::Image { rect: R { x: left, y: cy - icon / 2.0, w: icon, h: icon }, art: n.icon.clone(), radius: 8.0, placeholder: c.chip },
        chip(c, w - 14.0 - dismiss_w, cy - CHIP_H / 2.0, dismiss_w, "Dismiss", Action::DismissNotice),
    ];
    // "Discord · 4 new" when the banner stands for a burst of messages.
    let app = if n.count > 1 { format!("{} · {} new", n.app, n.count) } else { n.app.clone() };
    if n.body.is_empty() {
        els.push(clipped(tx, cy - 10.0, 12.0, 400, &app, c.dim, text_w));
        els.push(clipped(tx, cy + 9.0, 15.0, 600, &n.title, c.fg, text_w));
    } else {
        els.push(clipped(tx, cy - 20.0, 12.0, 400, &app, c.dim, text_w));
        els.push(clipped(tx, cy - 1.0, 15.0, 600, &n.title, c.fg, text_w));
        els.push(clipped(tx, cy + 18.0, 13.0, 400, &n.body, c.dim, text_w));
    }
    els
}

/// Volume: speaker, level bar, number. Battery: icon, status, percentage.
fn hud_layout(hud: &Hud, c: &Colors, w: f32, h: f32) -> Vec<El> {
    let cy = h / 2.0;
    match *hud {
        Hud::Volume { level, muted } => {
            let glyph = match (muted, level) {
                (true, _) | (_, 0.0) => Glyph::SpeakerMuted,
                (_, l) if l < 0.5 => Glyph::Speaker { waves: 1 },
                _ => Glyph::Speaker { waves: 2 },
            };
            let color = if muted { c.dim } else { c.fg };
            let (left, right) = (44.0, w - 56.0);
            vec![
                El::Icon { cx: 24.0, cy, s: 8.0, glyph, color },
                El::Progress {
                    rect: R { x: left, y: cy - 2.5, w: right - left, h: 5.0 },
                    frac: if muted { 0.0 } else { level },
                    color,
                    track: c.fg.with_alpha(40),
                },
                text(
                    w - 14.0,
                    cy,
                    14.0,
                    600,
                    &if muted { "Mute".to_string() } else { format!("{}", (level * 100.0).round()) },
                    color,
                    Align::Right,
                ),
            ]
        }
        Hud::Battery { percent, charging, low } => {
            let (green, red) = if c.light_surface { (DEEP_GREEN, DEEP_RED) } else { (GREEN, RED) };
            let color = if charging { green } else if low { red } else { c.fg };
            let status = if charging { "Charging" } else if low { "Low battery" } else { "On battery" };
            vec![
                El::Icon { cx: 26.0, cy, s: 9.0, glyph: Glyph::Battery { percent }, color },
                text(46.0, cy, 14.0, 600, status, c.fg, Align::Left),
                text(w - 14.0, cy, 14.0, 600, &format!("{percent}%"), color, Align::Right),
            ]
        }
    }
}

/// Art on the left; waveform (or the running timer) on the right.
fn media_compact(m: &MediaView, c: &Colors, w: f32, h: f32) -> Vec<El> {
    let d = (h - 12.0).max(8.0);
    let accent = c.music_accent(m.accent);
    let mut els = vec![El::Image { rect: R { x: 8.0, y: (h - d) / 2.0, w: d, h: d }, art: m.art.clone(), radius: 6.0, placeholder: c.chip }];
    match &m.timer {
        Some(t) => {
            let color = if t.running { c.orange } else { c.dim };
            els.push(text(w - 14.0, h / 2.0, 15.0, 600, &t.label, color, Align::Right));
        }
        None => els.push(El::Bars { x: w - 14.0 - BARS_W, cy: h / 2.0, h: h * 0.45, t: m.t, playing: m.playing, color: accent }),
    }
    els
}

/// The expanded player: art + titles, progress, transport controls.
fn media_card(m: &MediaView, c: &Colors, w: f32, h: f32) -> Vec<El> {
    let accent = c.music_accent(m.accent);
    let art = 56.0;
    let tx = PAD + art + 12.0;
    let top = 16.0;

    // Top-right chip: jump to the timer (showing it, if one is running).
    let (chip_label, chip_w) = match &m.timer {
        Some(t) => (format!("Timer {}", t.label), 104.0),
        None => ("Timer".to_string(), 64.0),
    };
    let text_w = w - tx - PAD - chip_w - 10.0;

    let mut els = vec![
        El::Image { rect: R { x: PAD, y: top, w: art, h: art }, art: m.art.clone(), radius: 10.0, placeholder: c.chip },
        clipped(tx, top + 9.0, 12.0, 400, &m.app, c.dim, text_w),
        clipped(tx, top + 29.0, 16.0, 600, if m.title.is_empty() { "Unknown title" } else { &m.title }, c.fg, text_w),
        clipped(tx, top + 48.0, 13.0, 400, &m.artist, c.dim, text_w),
        chip(c, w - PAD - chip_w, top, chip_w, &chip_label, Action::FocusTimer),
    ];

    let bar_cy = top + art + 18.0;
    if let Some((frac, elapsed, remaining)) = &m.progress {
        let (left, right) = (PAD + 42.0, w - PAD - 48.0);
        els.push(text(PAD, bar_cy, 12.0, 400, elapsed, c.dim, Align::Left));
        els.push(El::Progress {
            rect: R { x: left, y: bar_cy - 2.0, w: right - left, h: 4.0 },
            frac: *frac,
            color: accent,
            track: c.fg.with_alpha(40),
        });
        els.push(text(w - PAD, bar_cy, 12.0, 400, remaining, c.dim, Align::Right));
    }

    let controls_cy = h - PAD - 18.0;
    let skip = |enabled: bool| if enabled { c.fg } else { c.fg.with_alpha(70) };
    els.push(round_button(w / 2.0 - 60.0 - 18.0, controls_cy, 36.0, c.chip, Glyph::Previous, skip(m.can_prev), Action::MediaPrevious));
    els.push(round_button(
        w / 2.0 - 21.0,
        controls_cy,
        42.0,
        accent.with_alpha(60),
        if m.playing { Glyph::Pause } else { Glyph::Play },
        accent,
        Action::MediaToggle,
    ));
    els.push(round_button(w / 2.0 + 60.0 - 18.0, controls_cy, 36.0, c.chip, Glyph::Next, skip(m.can_next), Action::MediaNext));
    els
}

/// The action of the topmost button under (x, y), in island-local DIPs.
pub fn hit(els: &[El], x: f32, y: f32) -> Option<Action> {
    els.iter().rev().find_map(|el| match el {
        El::Button { rect, action, .. } if rect.contains(x, y) => Some(action.clone()),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::shape::{Mode, size_for};
    use crate::island::state::{AlarmEdit, AlarmRow, PickerView, Tab, TimerMini};
    use crate::theme::color::WHITE;

    fn palette() -> Palette {
        Palette { fill: Rgba::rgb(18, 18, 18), border: None, text: WHITE, backdrop: None }
    }

    fn expanded() -> (f32, f32) {
        size_for(Mode::Expanded, 200.0, 36.0, false)
    }

    fn buttons(els: &[El]) -> Vec<(R, Action)> {
        els.iter()
            .filter_map(|e| match e {
                El::Button { rect, action, .. } => Some((*rect, action.clone())),
                _ => None,
            })
            .collect()
    }

    fn actions(view: &View) -> Vec<Action> {
        let (w, h) = expanded();
        buttons(&layout(view, w, h, &palette())).into_iter().map(|b| b.1).collect()
    }

    fn timer(compact: bool, stopwatch: bool, media: bool) -> View {
        View::Timer { label: "4:59".into(), ring: 0.5, running: true, stopwatch, compact, media }
    }

    fn music(compact: bool, timer: bool, progress: bool) -> View {
        View::Media(MediaView {
            compact,
            app: "Spotify".into(),
            title: "A very long song title that will certainly not fit".into(),
            artist: "Artist".into(),
            art: None,
            accent: Some(Rgba::rgb(200, 40, 80)),
            playing: true,
            progress: progress.then(|| (0.4, "1:20".into(), "-2:00".into())),
            can_prev: true,
            can_next: false,
            timer: timer.then(|| TimerMini { label: "4:59".into(), running: true }),
            t: 1.0,
        })
    }

    fn picker_on(tab: Tab, media: bool, alarms: usize, editing: bool) -> View {
        View::Picker(PickerView {
            media,
            tab,
            custom_min: 10,
            alarms: (0..alarms).map(|i| AlarmRow { time: format!("{}:30 AM", 7 + i), daily: i % 2 == 0, on: i != 1 }).collect(),
            editing: editing.then(|| AlarmEdit { time: "7:30 AM".into(), daily: false }),
        })
    }

    fn picker(media: bool) -> View {
        picker_on(Tab::Timer, media, 0, false)
    }

    fn expanded_views() -> Vec<View> {
        let mut views = vec![
            timer(false, false, false),
            timer(false, false, true),
            timer(false, true, true),
            View::Done { compact: false, alarm: None },
            View::Done { compact: false, alarm: Some("7:30 AM".into()) },
            music(false, false, true),
            music(false, true, true),
            music(false, true, false),
        ];
        for media in [false, true] {
            views.push(picker_on(Tab::Timer, media, 0, false));
            views.push(picker_on(Tab::Stopwatch, media, 0, false));
            for n in 0..=crate::alarms::MAX_ALARMS {
                views.push(picker_on(Tab::Alarm, media, n, false));
            }
            views.push(picker_on(Tab::Alarm, media, 2, true));
        }
        views
    }

    #[test]
    fn all_buttons_fit_inside_the_expanded_island() {
        let (w, h) = expanded();
        for view in expanded_views() {
            for (r, a) in buttons(&layout(&view, w, h, &palette())) {
                assert!(r.x >= 0.0 && r.y >= 0.0 && r.x + r.w <= w && r.y + r.h <= h, "{a:?} at {r:?} in {view:?}");
            }
        }
    }

    #[test]
    fn buttons_never_overlap() {
        let (w, h) = expanded();
        for view in expanded_views() {
            let bs = buttons(&layout(&view, w, h, &palette()));
            for (i, (a, _)) in bs.iter().enumerate() {
                for (b, _) in &bs[i + 1..] {
                    let apart = a.x + a.w <= b.x || b.x + b.w <= a.x || a.y + a.h <= b.y || b.y + b.h <= a.y;
                    assert!(apart, "{a:?} overlaps {b:?} in {view:?}");
                }
            }
        }
    }

    const TABS: [Action; 3] = [Action::ShowTab(Tab::Alarm), Action::ShowTab(Tab::Timer), Action::ShowTab(Tab::Stopwatch)];

    #[test]
    fn three_tabs_then_the_timer_tools() {
        let mut want = TABS.to_vec();
        want.extend([
            Action::StartTimer(60),
            Action::StartTimer(300),
            Action::StartTimer(900),
            Action::StartTimer(1500),
            Action::CustomLess,
            Action::CustomMore,
            Action::StartCustom,
        ]);
        assert_eq!(actions(&picker(false)), want);
        // With music, a ♪ button follows the tabs.
        assert_eq!(actions(&picker(true))[3], Action::FocusMedia);
    }

    #[test]
    fn tab_buttons_are_equal_squares_in_one_row() {
        let (w, h) = expanded();
        let bs = buttons(&layout(&picker(false), w, h, &palette()));
        let tabs: Vec<R> = bs.iter().filter(|b| TABS.contains(&b.1)).map(|b| b.0).collect();
        assert_eq!(tabs.len(), 3);
        assert!(tabs.windows(2).all(|p| p[0].y == p[1].y && (p[0].w - p[1].w).abs() < 1e-3 && p[0].x < p[1].x));
    }

    #[test]
    fn stopwatch_tab_starts_a_stopwatch() {
        assert!(actions(&picker_on(Tab::Stopwatch, false, 0, false)).contains(&Action::StartStopwatch));
    }

    #[test]
    fn alarm_tab_lists_alarms_and_offers_new_until_full() {
        let a = actions(&picker_on(Tab::Alarm, false, 2, false));
        for want in [Action::AlarmToggle(1), Action::AlarmRepeatAt(1), Action::AlarmDelete(1), Action::AlarmNew] {
            assert!(a.contains(&want), "missing {want:?}");
        }
        let full = actions(&picker_on(Tab::Alarm, false, crate::alarms::MAX_ALARMS, false));
        assert!(!full.contains(&Action::AlarmNew));
    }

    #[test]
    fn alarm_editor_has_steppers_and_save() {
        let a = actions(&picker_on(Tab::Alarm, false, 0, true));
        for want in [
            Action::AlarmHour(-1),
            Action::AlarmHour(1),
            Action::AlarmMinute(-5),
            Action::AlarmMinute(5),
            Action::AlarmRepeat,
            Action::AlarmCancel,
            Action::AlarmSave,
        ] {
            assert!(a.contains(&want), "missing {want:?}");
        }
    }

    #[test]
    fn ringing_alarm_offers_dismiss_and_snooze() {
        let a = actions(&View::Done { compact: false, alarm: Some("7:30 AM".into()) });
        assert_eq!(a, vec![Action::Dismiss, Action::Snooze]);
    }

    #[test]
    fn music_card_has_transport_and_timer_chip() {
        let a = actions(&music(false, false, true));
        for want in [Action::MediaPrevious, Action::MediaToggle, Action::MediaNext, Action::FocusTimer] {
            assert!(a.contains(&want), "missing {want:?}");
        }
    }

    #[test]
    fn long_titles_are_width_limited() {
        let (w, h) = expanded();
        let els = layout(&music(false, true, true), w, h, &palette());
        let chip_x = buttons(&els).iter().find(|b| b.1 == Action::FocusTimer).unwrap().0.x;
        for el in &els {
            if let El::Text { x, max_w: Some(m), .. } = el {
                assert!(x + m <= chip_x, "text runs under the chip");
            }
        }
    }

    #[test]
    fn hit_finds_buttons_and_misses_background() {
        let (w, h) = expanded();
        let els = layout(&timer(false, false, false), w, h, &palette());
        for (r, action) in buttons(&els) {
            assert_eq!(hit(&els, r.x + r.w / 2.0, r.y + r.h / 2.0), Some(action));
        }
        assert_eq!(hit(&els, 2.0, 2.0), None);
    }

    #[test]
    fn clock_puts_date_left_and_time_right() {
        let els = layout(&View::Clock { date: "Mon 7 Dec".into(), time: "11:24".into() }, 200.0, 36.0, &palette());
        assert!(matches!(&els[0], El::Text { text, align: Align::Left, .. } if text == "Mon 7 Dec"));
        assert!(matches!(&els[1], El::Text { text, align: Align::Right, .. } if text == "11:24"));
    }

    #[test]
    fn compact_views_have_no_buttons() {
        let clock = View::Clock { date: "Mon 7 Dec".into(), time: "11:24".into() };
        for view in [timer(true, false, false), View::Done { compact: true, alarm: None }, View::Empty, clock, music(true, false, false), music(true, true, false)] {
            assert!(buttons(&layout(&view, 320.0, 36.0, &palette())).is_empty());
        }
    }

    #[test]
    fn compact_music_shows_bars_or_timer() {
        let els = layout(&music(true, false, false), 320.0, 36.0, &palette());
        assert!(els.iter().any(|e| matches!(e, El::Bars { .. })));
        let els = layout(&music(true, true, false), 320.0, 36.0, &palette());
        assert!(els.iter().any(|e| matches!(e, El::Text { text, .. } if text == "4:59")));
    }

    #[test]
    fn now_playing_spans_under_pause_and_stop() {
        let (w, h) = expanded();
        let bs = buttons(&layout(&timer(false, false, true), w, h, &palette()));
        let find = |a: Action| bs.iter().find(|b| b.1 == a).unwrap().0;
        let (pause, stop, now) = (find(Action::PauseResume), find(Action::Stop), find(Action::FocusMedia));
        // Pause and Stop share a row; "Now playing" sits below, exactly as wide as the pair.
        assert_eq!(pause.y, stop.y);
        assert!(now.y >= pause.y + pause.h);
        assert_eq!(now.x, pause.x);
        assert!((now.x + now.w - (stop.x + stop.w)).abs() < 1e-3);
        // Bottom-aligned with "+1 min".
        assert_eq!(now.y, find(Action::AddMinute).y);
    }

    fn texts(els: &[El]) -> Vec<String> {
        els.iter()
            .filter_map(|e| match e {
                El::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn volume_hud_shows_level() {
        let els = layout(&View::Hud(Hud::Volume { level: 0.45, muted: false }), 320.0, 36.0, &palette());
        assert!(buttons(&els).is_empty());
        assert_eq!(texts(&els), vec!["45"]);
        assert!(els.iter().any(|e| matches!(e, El::Progress { frac, .. } if (*frac - 0.45).abs() < 1e-6)));
        assert!(els.iter().any(|e| matches!(e, El::Icon { glyph: Glyph::Speaker { waves: 1 }, .. })));
    }

    #[test]
    fn muted_volume_hud() {
        let els = layout(&View::Hud(Hud::Volume { level: 0.8, muted: true }), 320.0, 36.0, &palette());
        assert_eq!(texts(&els), vec!["Mute"]);
        assert!(els.iter().any(|e| matches!(e, El::Icon { glyph: Glyph::SpeakerMuted, .. })));
        assert!(els.iter().any(|e| matches!(e, El::Progress { frac, .. } if *frac == 0.0)));
    }

    #[test]
    fn battery_hud_states() {
        let hud = |charging, low| View::Hud(Hud::Battery { percent: 15, charging, low });
        assert_eq!(texts(&layout(&hud(true, false), 320.0, 36.0, &palette())), vec!["Charging", "15%"]);
        assert_eq!(texts(&layout(&hud(false, true), 320.0, 36.0, &palette())), vec!["Low battery", "15%"]);
    }

    fn sample_notice() -> Notice {
        Notice {
            app: "Snipping Tool".into(),
            aumid: "Microsoft.ScreenSketch_8wekyb3d8bbwe!App".into(),
            title: "Screenshot copied to clipboard".into(),
            body: "Select here to mark up and share.".into(),
            icon: None,
            received: std::time::SystemTime::now(),
            count: 1,
        }
    }

    #[test]
    fn a_burst_shows_its_count() {
        let (w, h) = size_for(Mode::Notice, 200.0, 36.0, false);
        let n = Notice { app: "Discord".into(), count: 4, ..sample_notice() };
        assert_eq!(texts(&layout(&View::Notice(n), w, h, &palette()))[0], "Discord · 4 new");
    }

    #[test]
    fn notice_opens_on_click_and_has_a_dismiss_button() {
        let (w, h) = size_for(Mode::Notice, 200.0, 36.0, false);
        let els = layout(&View::Notice(sample_notice()), w, h, &palette());
        let dismiss = buttons(&els).into_iter().find(|b| b.1 == Action::DismissNotice).unwrap().0;
        // Dismiss wins where it is; anywhere else opens the app.
        assert_eq!(hit(&els, dismiss.x + dismiss.w / 2.0, dismiss.y + dismiss.h / 2.0), Some(Action::DismissNotice));
        assert_eq!(hit(&els, 30.0, h / 2.0), Some(Action::OpenNotice));
        assert_eq!(hit(&els, w / 2.0, 4.0), Some(Action::OpenNotice));
        // Dismiss sits inside the banner, on the right, vertically centered.
        assert!(dismiss.x + dismiss.w <= w && dismiss.x > w / 2.0);
        assert!((dismiss.y + dismiss.h / 2.0 - h / 2.0).abs() < 0.5);
    }

    #[test]
    fn notice_text_never_runs_under_dismiss() {
        let (w, h) = size_for(Mode::Notice, 200.0, 36.0, false);
        let els = layout(&View::Notice(sample_notice()), w, h, &palette());
        let dismiss_x = buttons(&els).into_iter().find(|b| b.1 == Action::DismissNotice).unwrap().0.x;
        assert_eq!(texts(&els), vec!["Snipping Tool", "Screenshot copied to clipboard", "Select here to mark up and share."]);
        for el in &els {
            if let El::Text { x, cy, size, max_w: Some(m), .. } = el {
                assert!(x + m <= dismiss_x, "text runs under Dismiss");
                assert!(cy - size * 0.6 >= 0.0 && cy + size * 0.6 <= h, "text outside the banner vertically");
            }
        }
    }

    #[test]
    fn stopwatch_has_no_add_minute() {
        assert!(!actions(&timer(false, true, false)).contains(&Action::AddMinute));
    }

    #[test]
    fn bright_accent_is_darkened_on_light_surfaces() {
        let light = Palette { fill: Rgba::rgb(243, 243, 243), border: None, text: crate::theme::color::NEAR_BLACK, backdrop: None };
        let c = Colors::new(&light);
        assert!(c.music_accent(Some(Rgba::rgb(255, 230, 120))).luminance() < 0.35);
    }
}
