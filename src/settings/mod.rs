//! The Settings window: every option in one Windows 11-style page, with an
//! accent color picker (saturation/brightness square, hue, opacity, HEX and
//! presets) in the style of TranslucentTB's. Changes apply live and are
//! saved to the config file.
//!
//! This file is the pure part: what each control does (`Cmd`) and where it
//! goes (`layout`). `win.rs` is the window around it.

mod win;

pub use win::{close, open, refresh};

use crate::config::{Config, MonitorChoice};
use crate::island::state::Action;
use crate::placement::Anchor;
use crate::taskbar::Slot;
use crate::theme::color::{Rgba, NEAR_BLACK, WHITE};
use crate::theme::{Mode, ThemeKind};
use crate::ui::{Align, El, R};

/// The window's content size, in DIPs.
pub const W: f32 = 760.0;
pub const H: f32 = 700.0;

/// What a control does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Cmd {
    Theme(ThemeKind),
    Mode(Mode),
    BlurOpacity(u8),
    Corner(u8),
    ToggleBorder,
    Anchor(Anchor),
    ToggleDock,
    Slot(Slot),
    Monitor(MonitorChoice),
    ToggleClock,
    ToggleFullscreen,
    ToggleAutostart,
    /// Use this accent color (keeps the current opacity).
    Preset(Rgba),
    WindowsAccent,
    FocusHex,
    OpenFile,
}

/// A few good starting colors, Windows 11's accent palette style.
pub const PRESETS: [Rgba; 8] = [
    Rgba::rgb(0x00, 0x78, 0xD4),
    Rgba::rgb(0x2B, 0x57, 0x97),
    Rgba::rgb(0x10, 0x7C, 0x10),
    Rgba::rgb(0x00, 0x99, 0xBC),
    Rgba::rgb(0x88, 0x17, 0x98),
    Rgba::rgb(0xE8, 0x11, 0x23),
    Rgba::rgb(0xFF, 0x8C, 0x00),
    Rgba::rgb(0x5D, 0x5A, 0x58),
];

/// Everything the page shows.
#[derive(Debug, Clone)]
pub struct View {
    pub cfg: Config,
    pub autostart: bool,
    /// The picker's hue (degrees), saturation and value (0..1) and opacity.
    pub hsv: (f32, f32, f32),
    pub alpha: u8,
    /// The HEX field's text, and whether you're typing in it.
    pub hex: String,
    pub hex_focus: bool,
    /// Window colors follow Windows' own light/dark mode.
    pub dark: bool,
    /// Windows' accent color (selection highlight).
    pub accent: Rgba,
}

/// Controls plus the picker's drag areas (all in DIPs).
pub struct Layout {
    pub els: Vec<El>,
    pub sv: R,
    pub hue: R,
    pub alpha: R,
}

/// The window's background color.
pub fn background(dark: bool) -> Rgba {
    if dark { Rgba::rgb(32, 32, 32) } else { Rgba::rgb(243, 243, 243) }
}

const PAD: f32 = 24.0;
const LEFT_W: f32 = 420.0;
const RIGHT_X: f32 = PAD + LEFT_W + 24.0;
const RIGHT_W: f32 = W - RIGHT_X - PAD;
const BTN_H: f32 = 32.0;
const GAP: f32 = 6.0;
/// Each setting: a label, then its controls 18 DIPs below.
const LABEL_TO_ROW: f32 = 18.0;
const ROW_STEP: f32 = 66.0;
const TOP: f32 = 70.0;

struct Look {
    fg: Rgba,
    dim: Rgba,
    chip: Rgba,
    accent: Rgba,
    on_accent: Rgba,
}

fn text(x: f32, cy: f32, size: f32, weight: u16, s: &str, color: Rgba, align: Align) -> El {
    El::Text { x, cy, size, weight, text: s.to_string(), color, align, max_w: None }
}

fn button(l: &Look, r: R, label: &str, on: bool, cmd: Cmd) -> El {
    let (fill, fg) = if on { (l.accent, l.on_accent) } else { (l.chip, l.fg) };
    El::Button { rect: r, fill, label: Some(label.to_string()), glyph: None, fg, action: Action::Setting(cmd) }
}

/// A row of equal buttons across `width`, starting at (x, y).
fn segmented(l: &Look, els: &mut Vec<El>, x: f32, y: f32, width: f32, items: &[(&str, bool, Cmd)]) {
    let n = items.len() as f32;
    let bw = (width - GAP * (n - 1.0)) / n;
    for (i, (label, on, cmd)) in items.iter().enumerate() {
        els.push(button(l, R { x: x + i as f32 * (bw + GAP), y, w: bw, h: BTN_H }, label, *on, *cmd));
    }
}

pub fn layout(v: &View) -> Layout {
    let fg = if v.dark { WHITE } else { NEAR_BLACK };
    let l = Look {
        fg,
        dim: fg.with_alpha(160),
        chip: fg.with_alpha(22),
        accent: v.accent,
        on_accent: v.accent.best_text(),
    };
    let c = &v.cfg;
    let mut els = vec![text(PAD, 34.0, 22.0, 600, "Efficiency Bar settings", l.fg, Align::Left)];
    // Setting `i` in the left column: its label, then the y of its controls.
    let row = |els: &mut Vec<El>, i: usize, label: &str| {
        let y = TOP + i as f32 * ROW_STEP;
        els.push(text(PAD, y + 6.0, 13.0, 600, label, l.dim, Align::Left));
        y + LABEL_TO_ROW
    };

    let y = row(&mut els, 0, "Theme");
    let themes: Vec<(&str, bool, Cmd)> = ThemeKind::ALL.iter().map(|&t| (t.short(), c.theme == t, Cmd::Theme(t))).collect();
    segmented(&l, &mut els, PAD, y, LEFT_W, &themes);

    let y = row(&mut els, 1, "Mode");
    let modes: Vec<(&str, bool, Cmd)> = Mode::ALL.iter().map(|&m| (m.label(), c.mode == m, Cmd::Mode(m))).collect();
    segmented(&l, &mut els, PAD, y, LEFT_W, &modes);

    let y = row(&mut els, 2, "Blur opacity");
    let steps: Vec<(String, u8)> = [0u8, 25, 50, 75, 100].iter().map(|&p| (format!("{p}%"), p)).collect();
    let opacity: Vec<(&str, bool, Cmd)> =
        steps.iter().map(|(s, p)| (s.as_str(), c.blur_opacity == *p, Cmd::BlurOpacity(*p))).collect();
    segmented(&l, &mut els, PAD, y, LEFT_W, &opacity);

    let y = row(&mut els, 3, "Corners");
    let radii: Vec<(String, u8)> = [4u8, 8, 12, 16].iter().map(|&r| (format!("{r}"), r)).collect();
    let corners: Vec<(&str, bool, Cmd)> =
        radii.iter().map(|(s, r)| (s.as_str(), c.corner_radius.round() as u8 == *r, Cmd::Corner(*r))).collect();
    segmented(&l, &mut els, PAD, y, LEFT_W - 130.0, &corners);
    els.push(button(&l, R { x: PAD + LEFT_W - 120.0, y, w: 120.0, h: BTN_H }, "Border", c.border, Cmd::ToggleBorder));

    let y = row(&mut els, 4, "Position");
    for (i, &a) in Anchor::ALL.iter().enumerate() {
        let bw = (LEFT_W - 2.0 * GAP) / 3.0;
        let (col, line) = (i % 3, i / 3);
        // ALL is top-center, top-left, top-right…: show left, center, right.
        let col = [1, 0, 2][col];
        let r = R { x: PAD + col as f32 * (bw + GAP), y: y + line as f32 * (BTN_H + GAP), w: bw, h: BTN_H };
        // While docked the island sits in the taskbar, so no position is lit.
        els.push(button(&l, r, a.label(), !c.taskbar && c.anchor == a, Cmd::Anchor(a)));
    }

    // Position takes two rows of buttons; everything below shifts down.
    let shift = BTN_H + GAP;
    let row_at = |els: &mut Vec<El>, i: usize, label: &str| {
        let y = TOP + i as f32 * ROW_STEP + shift;
        els.push(text(PAD, y + 6.0, 13.0, 600, label, l.dim, Align::Left));
        y + LABEL_TO_ROW
    };

    let y = row_at(&mut els, 5, "Taskbar");
    els.push(button(&l, R { x: PAD, y, w: 150.0, h: BTN_H }, "Dock in taskbar", c.taskbar, Cmd::ToggleDock));
    let slots: Vec<(&str, bool, Cmd)> = Slot::ALL.iter().map(|&s| (s.label(), c.taskbar && c.taskbar_slot == s, Cmd::Slot(s))).collect();
    segmented(&l, &mut els, PAD + 160.0, y, LEFT_W - 160.0, &slots);

    let y = row_at(&mut els, 6, "Monitor");
    segmented(
        &l,
        &mut els,
        PAD,
        y,
        LEFT_W,
        &[
            ("Primary", c.monitor == MonitorChoice::Primary, Cmd::Monitor(MonitorChoice::Primary)),
            ("Follow active window", c.monitor == MonitorChoice::Active, Cmd::Monitor(MonitorChoice::Active)),
        ],
    );

    let y = row_at(&mut els, 7, "Behavior");
    segmented(
        &l,
        &mut els,
        PAD,
        y,
        LEFT_W,
        &[
            ("Date & time", c.show_clock, Cmd::ToggleClock),
            ("Hide in full-screen", c.hide_in_fullscreen, Cmd::ToggleFullscreen),
            ("Start with Windows", v.autostart, Cmd::ToggleAutostart),
        ],
    );

    els.push(button(&l, R { x: PAD, y: H - PAD - BTN_H, w: 170.0, h: BTN_H }, "Open settings file", false, Cmd::OpenFile));

    // Right column: the accent color picker.
    let (hue, s, val) = v.hsv;
    let color = Rgba::from_hsv(hue, s, val).with_alpha(v.alpha);
    els.push(text(RIGHT_X, TOP + 6.0, 13.0, 600, "Accent color", l.dim, Align::Left));
    let sv = R { x: RIGHT_X, y: TOP + LABEL_TO_ROW, w: RIGHT_W, h: 180.0 };
    let hue_bar = R { x: RIGHT_X, y: sv.y + sv.h + 12.0, w: RIGHT_W, h: 16.0 };
    let alpha_bar = R { x: RIGHT_X, y: hue_bar.y + hue_bar.h + 10.0, w: RIGHT_W, h: 16.0 };
    els.push(El::SvSquare { rect: sv, hue });
    els.push(El::HueBar { rect: hue_bar });
    els.push(El::AlphaBar { rect: alpha_bar, color });
    // Markers: where the current color sits on each.
    let marker = |cx: f32, cy: f32| El::Ring { cx, cy, r: 7.0, width: 2.5, progress: 1.0, color: WHITE, track: Rgba::rgb(0, 0, 0).with_alpha(90) };
    els.push(marker(sv.x + s * sv.w, sv.y + (1.0 - val) * sv.h));
    els.push(marker(hue_bar.x + hue / 360.0 * hue_bar.w, hue_bar.y + hue_bar.h / 2.0));
    els.push(marker(alpha_bar.x + v.alpha as f32 / 255.0 * alpha_bar.w, alpha_bar.y + alpha_bar.h / 2.0));

    // Preview swatch and HEX field.
    let hy = alpha_bar.y + alpha_bar.h + 16.0;
    els.push(El::Image { rect: R { x: RIGHT_X, y: hy, w: BTN_H, h: BTN_H }, art: None, radius: 6.0, placeholder: color });
    let field = R { x: RIGHT_X + BTN_H + 8.0, y: hy, w: RIGHT_W - BTN_H - 8.0, h: BTN_H };
    let shown = if v.hex_focus { format!("{}|", v.hex) } else { v.hex.clone() };
    els.push(El::Button { rect: field, fill: l.chip, label: Some(shown), glyph: None, fg: l.fg, action: Action::Setting(Cmd::FocusHex) });
    if v.hex_focus {
        els.push(El::Outline { rect: field, radius: 8.0, width: 2.0, color: l.accent });
    }

    // Presets, then Windows' own accent.
    let py = hy + BTN_H + 14.0;
    let n = PRESETS.len() as f32;
    let sw = (RIGHT_W - GAP * (n - 1.0)) / n;
    for (i, p) in PRESETS.iter().enumerate() {
        els.push(El::Button {
            rect: R { x: RIGHT_X + i as f32 * (sw + GAP), y: py, w: sw, h: sw },
            fill: *p,
            label: None,
            glyph: None,
            fg: l.fg,
            action: Action::Setting(Cmd::Preset(*p)),
        });
    }
    els.push(button(&l, R { x: RIGHT_X, y: py + sw + 10.0, w: RIGHT_W, h: BTN_H }, "Use Windows accent color", false, Cmd::WindowsAccent));
    els.push(text(RIGHT_X, py + sw + 10.0 + BTN_H + 18.0, 12.0, 400, "Choosing a color switches to the Accent theme.", l.dim, Align::Left));

    Layout { els, sv, hue: hue_bar, alpha: alpha_bar }
}

/// Where a point lands in the picker: new (hue, saturation, value, alpha).
pub fn pick(l: &Layout, target: Drag, x: f32, y: f32, hsv: (f32, f32, f32), alpha: u8) -> ((f32, f32, f32), u8) {
    let frac = |v: f32, start: f32, len: f32| ((v - start) / len).clamp(0.0, 1.0);
    let (h, s, v) = hsv;
    match target {
        Drag::Sv => ((h, frac(x, l.sv.x, l.sv.w), 1.0 - frac(y, l.sv.y, l.sv.h)), alpha),
        Drag::Hue => ((frac(x, l.hue.x, l.hue.w) * 360.0, s, v), alpha),
        Drag::Alpha => ((h, s, v), (frac(x, l.alpha.x, l.alpha.w) * 255.0).round() as u8),
    }
}

/// Which part of the picker is being dragged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drag {
    Sv,
    Hue,
    Alpha,
}

/// The picker part under (x, y), if any.
pub fn drag_target(l: &Layout, x: f32, y: f32) -> Option<Drag> {
    if l.sv.contains(x, y) {
        Some(Drag::Sv)
    } else if l.hue.contains(x, y) {
        Some(Drag::Hue)
    } else if l.alpha.contains(x, y) {
        Some(Drag::Alpha)
    } else {
        None
    }
}

/// Typing in the HEX field: keep '#' then up to 8 hex digits.
pub fn type_hex(current: &str, ch: char) -> String {
    let digits: String = current.trim_start_matches('#').chars().filter(|c| c.is_ascii_hexdigit()).collect();
    let digits = if ch.is_ascii_hexdigit() && digits.len() < 8 {
        format!("{digits}{}", ch.to_ascii_uppercase())
    } else if ch == '\u{8}' {
        digits[..digits.len().saturating_sub(1)].to_string()
    } else {
        digits
    };
    format!("#{digits}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(dark: bool) -> View {
        View {
            cfg: Config::default(),
            autostart: false,
            hsv: (215.0, 0.7, 0.6),
            alpha: 255,
            hex: "#2B5797".into(),
            hex_focus: false,
            dark,
            accent: Rgba::rgb(0, 120, 212),
        }
    }

    fn buttons(l: &Layout) -> Vec<(R, Cmd)> {
        l.els
            .iter()
            .filter_map(|e| match e {
                El::Button { rect, action: Action::Setting(cmd), .. } => Some((*rect, *cmd)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn every_control_is_inside_the_window_and_none_overlap() {
        for dark in [true, false] {
            let l = layout(&view(dark));
            let bs = buttons(&l);
            for (r, cmd) in &bs {
                assert!(r.x >= 0.0 && r.y >= 0.0 && r.x + r.w <= W && r.y + r.h <= H, "{cmd:?} at {r:?}");
            }
            for (i, (a, ca)) in bs.iter().enumerate() {
                for (b, cb) in &bs[i + 1..] {
                    let apart = a.x + a.w <= b.x || b.x + b.w <= a.x || a.y + a.h <= b.y || b.y + b.h <= a.y;
                    assert!(apart, "{ca:?} overlaps {cb:?}");
                }
            }
        }
    }

    #[test]
    fn every_setting_has_its_controls() {
        let cmds: Vec<Cmd> = buttons(&layout(&view(true))).into_iter().map(|b| b.1).collect();
        let mut want: Vec<Cmd> = ThemeKind::ALL.iter().map(|&t| Cmd::Theme(t)).collect();
        want.extend(Mode::ALL.iter().map(|&m| Cmd::Mode(m)));
        want.extend([0u8, 25, 50, 75, 100].map(Cmd::BlurOpacity));
        want.extend([4u8, 8, 12, 16].map(Cmd::Corner));
        want.extend(Anchor::ALL.iter().map(|&a| Cmd::Anchor(a)));
        want.extend(Slot::ALL.iter().map(|&s| Cmd::Slot(s)));
        want.extend(PRESETS.map(Cmd::Preset));
        want.extend([
            Cmd::ToggleBorder,
            Cmd::ToggleDock,
            Cmd::Monitor(MonitorChoice::Primary),
            Cmd::Monitor(MonitorChoice::Active),
            Cmd::ToggleClock,
            Cmd::ToggleFullscreen,
            Cmd::ToggleAutostart,
            Cmd::WindowsAccent,
            Cmd::FocusHex,
            Cmd::OpenFile,
        ]);
        for w in want {
            assert!(cmds.contains(&w), "missing {w:?}");
        }
    }

    #[test]
    fn current_choices_are_highlighted() {
        let mut v = view(true);
        v.cfg.theme = ThemeKind::Blur;
        let l = layout(&v);
        let fill_of = |cmd: Cmd| {
            l.els.iter().find_map(|e| match e {
                El::Button { action: Action::Setting(c), fill, .. } if *c == cmd => Some(*fill),
                _ => None,
            })
        };
        assert_eq!(fill_of(Cmd::Theme(ThemeKind::Blur)), Some(v.accent));
        assert_ne!(fill_of(Cmd::Theme(ThemeKind::Opaque)), Some(v.accent));
    }

    #[test]
    fn picker_maps_points_to_colors() {
        let l = layout(&view(true));
        let (hsv, _) = pick(&l, Drag::Sv, l.sv.x + l.sv.w, l.sv.y, (100.0, 0.0, 0.0), 255);
        assert_eq!(hsv, (100.0, 1.0, 1.0)); // top-right: full saturation, full brightness
        let (hsv, _) = pick(&l, Drag::Hue, l.hue.x + l.hue.w / 2.0, l.hue.y, (0.0, 0.5, 0.5), 255);
        assert!((hsv.0 - 180.0).abs() < 1e-3);
        let (_, a) = pick(&l, Drag::Alpha, l.alpha.x - 50.0, l.alpha.y, (0.0, 0.5, 0.5), 255);
        assert_eq!(a, 0); // clamped at the left end
        assert_eq!(drag_target(&l, l.sv.x + 1.0, l.sv.y + 1.0), Some(Drag::Sv));
        assert_eq!(drag_target(&l, 1.0, 1.0), None);
    }

    #[test]
    fn hex_field_typing() {
        assert_eq!(type_hex("#2B57", 'a'), "#2B57A");
        assert_eq!(type_hex("#2B57", 'z'), "#2B57");
        assert_eq!(type_hex("#2B57", '\u{8}'), "#2B5");
        assert_eq!(type_hex("#", '\u{8}'), "#");
        assert_eq!(type_hex("#12345678", '9'), "#12345678");
    }
}
