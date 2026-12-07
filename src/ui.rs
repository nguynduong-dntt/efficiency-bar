//! Content layout: turns a `View` into positioned elements, in island-local
//! DIPs (0,0 = the island's top-left). Drawing and click hit-testing both use
//! the same element list, so what you see is exactly what you can click.

use crate::island::state::{Action, View};
use crate::theme::Palette;
use crate::theme::color::Rgba;

/// Timer orange, as on iOS; a darker shade for light surfaces.
const ORANGE: Rgba = Rgba::rgb(255, 159, 10);
const DEEP_ORANGE: Rgba = Rgba::rgb(196, 86, 0);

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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Right,
}

#[derive(Debug, Clone, PartialEq)]
pub enum El {
    /// Text whose line box is vertically centered on `cy`; `x` is the left
    /// or right edge depending on `align`.
    Text { x: f32, cy: f32, size: f32, weight: u16, text: String, color: Rgba, align: Align },
    /// A progress ring starting at 12 o'clock, filling clockwise.
    Ring { cx: f32, cy: f32, r: f32, width: f32, progress: f32, color: Rgba, track: Rgba },
    /// A clickable button: a circle if square, otherwise a rounded chip.
    Button { rect: R, fill: Rgba, label: Option<String>, glyph: Option<Glyph>, fg: Rgba, action: Action },
}

const PAD: f32 = 18.0;
const ICON_BUTTON: f32 = 44.0;
const CHIP_H: f32 = 30.0;

pub fn layout(view: &View, w: f32, h: f32, p: &Palette) -> Vec<El> {
    let fg = p.text;
    let dim = fg.with_alpha(150);
    let chip = fg.with_alpha(26);
    // Bright orange on dark surfaces, deep orange on light ones.
    let accent = if fg.luminance() > 0.5 { ORANGE } else { DEEP_ORANGE };

    let text = |x, cy, size, weight, s: &str, color, align| El::Text {
        x,
        cy,
        size,
        weight,
        text: s.to_string(),
        color,
        align,
    };
    let chip_button = |x, y, w, label: &str, action| El::Button {
        rect: R { x, y, w, h: CHIP_H },
        fill: chip,
        label: Some(label.to_string()),
        glyph: None,
        fg,
        action,
    };
    let compact_ring = |progress, color| {
        let d = (h - 14.0).max(8.0);
        El::Ring { cx: 12.0 + d / 2.0, cy: h / 2.0, r: d / 2.0, width: 3.0, progress, color, track: accent.with_alpha(45) }
    };

    match view {
        View::Empty => vec![],

        View::Timer { label, ring, running, compact: true, .. } => {
            let color = if *running { accent } else { dim };
            vec![compact_ring(*ring, color), text(w - 14.0, h / 2.0, 15.0, 600, label, color, Align::Right)]
        }

        View::Done { compact: true } => vec![
            compact_ring(1.0, accent),
            text(w - 14.0, h / 2.0, 15.0, 600, "Done", accent, Align::Right),
        ],

        View::Timer { label, running, stopwatch, compact: false, .. } => {
            let by = h / 2.0 - ICON_BUTTON / 2.0;
            let mut els = vec![
                text(PAD, PAD + 8.0, 13.0, 400, if *stopwatch { "Stopwatch" } else { "Timer" }, dim, Align::Left),
                text(PAD - 2.0, h / 2.0, 44.0, 400, label, fg, Align::Left),
                El::Button {
                    rect: R { x: w - PAD - 2.0 * ICON_BUTTON - 12.0, y: by, w: ICON_BUTTON, h: ICON_BUTTON },
                    fill: accent.with_alpha(55),
                    label: None,
                    glyph: Some(if *running { Glyph::Pause } else { Glyph::Play }),
                    fg: accent,
                    action: Action::PauseResume,
                },
                El::Button {
                    rect: R { x: w - PAD - ICON_BUTTON, y: by, w: ICON_BUTTON, h: ICON_BUTTON },
                    fill: chip,
                    label: None,
                    glyph: Some(Glyph::Close),
                    fg,
                    action: Action::Stop,
                },
            ];
            if !*stopwatch {
                els.push(chip_button(PAD, h - PAD - CHIP_H, 76.0, "+1 min", Action::AddMinute));
            }
            els
        }

        View::Done { compact: false } => vec![
            text(PAD, PAD + 8.0, 13.0, 400, "Timer", dim, Align::Left),
            text(PAD - 1.0, h / 2.0 - 2.0, 34.0, 600, "Time's up", accent, Align::Left),
            chip_button(PAD, h - PAD - CHIP_H, 86.0, "Dismiss", Action::Dismiss),
            chip_button(PAD + 86.0 + 8.0, h - PAD - CHIP_H, 76.0, "+1 min", Action::AddMinute),
        ],

        View::Picker => {
            let mut els = vec![text(PAD, PAD + 8.0, 13.0, 400, "Start a timer", dim, Align::Left)];
            let gap = 8.0;
            let cw = (w - 2.0 * PAD - 3.0 * gap) / 4.0;
            let row1 = PAD + 26.0;
            for (i, (label, secs)) in [("1 min", 60), ("5 min", 300), ("15 min", 900), ("25 min", 1500)]
                .into_iter()
                .enumerate()
            {
                els.push(chip_button(PAD + i as f32 * (cw + gap), row1, cw, label, Action::StartTimer(secs)));
            }
            els.push(chip_button(PAD, row1 + CHIP_H + gap, cw * 2.0 + gap, "Stopwatch", Action::StartStopwatch));
            els
        }
    }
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

    fn timer(compact: bool, stopwatch: bool) -> View {
        View::Timer { label: "4:59".into(), ring: 0.5, running: true, stopwatch, compact }
    }

    #[test]
    fn all_buttons_fit_inside_the_expanded_island() {
        let (w, h) = expanded();
        for view in [View::Picker, timer(false, false), timer(false, true), View::Done { compact: false }] {
            for (r, a) in buttons(&layout(&view, w, h, &palette())) {
                assert!(r.x >= 0.0 && r.y >= 0.0 && r.x + r.w <= w && r.y + r.h <= h, "{a:?} at {r:?}");
            }
        }
    }

    #[test]
    fn buttons_never_overlap() {
        let (w, h) = expanded();
        for view in [View::Picker, timer(false, false), View::Done { compact: false }] {
            let bs = buttons(&layout(&view, w, h, &palette()));
            for (i, (a, _)) in bs.iter().enumerate() {
                for (b, _) in &bs[i + 1..] {
                    let apart = a.x + a.w <= b.x || b.x + b.w <= a.x || a.y + a.h <= b.y || b.y + b.h <= a.y;
                    assert!(apart, "{a:?} overlaps {b:?}");
                }
            }
        }
    }

    #[test]
    fn picker_offers_presets_and_stopwatch() {
        let (w, h) = expanded();
        let actions: Vec<Action> = buttons(&layout(&View::Picker, w, h, &palette())).into_iter().map(|b| b.1).collect();
        assert_eq!(
            actions,
            vec![
                Action::StartTimer(60),
                Action::StartTimer(300),
                Action::StartTimer(900),
                Action::StartTimer(1500),
                Action::StartStopwatch,
            ]
        );
    }

    #[test]
    fn hit_finds_buttons_and_misses_background() {
        let (w, h) = expanded();
        let els = layout(&timer(false, false), w, h, &palette());
        for (r, action) in buttons(&els) {
            assert_eq!(hit(&els, r.x + r.w / 2.0, r.y + r.h / 2.0), Some(action));
        }
        assert_eq!(hit(&els, 2.0, 2.0), None);
    }

    #[test]
    fn compact_views_have_no_buttons() {
        for view in [timer(true, false), View::Done { compact: true }, View::Empty] {
            assert!(buttons(&layout(&view, 320.0, 36.0, &palette())).is_empty());
        }
    }

    #[test]
    fn stopwatch_has_no_add_minute() {
        let (w, h) = expanded();
        let actions: Vec<Action> = buttons(&layout(&timer(false, true), w, h, &palette())).into_iter().map(|b| b.1).collect();
        assert!(!actions.contains(&Action::AddMinute));
    }
}
