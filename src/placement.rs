//! Where the island sits on screen: anchors, DPI scaling and position math.
//! Pure functions only, so everything here is unit-testable.

use serde::Deserialize;

/// The six screen positions the island can be anchored to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Anchor {
    #[default]
    TopCenter,
    TopLeft,
    TopRight,
    BottomCenter,
    BottomLeft,
    BottomRight,
}

impl Anchor {
    pub const ALL: [Anchor; 6] = [
        Anchor::TopCenter,
        Anchor::TopLeft,
        Anchor::TopRight,
        Anchor::BottomCenter,
        Anchor::BottomLeft,
        Anchor::BottomRight,
    ];

    /// The config-file spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Anchor::TopCenter => "top-center",
            Anchor::TopLeft => "top-left",
            Anchor::TopRight => "top-right",
            Anchor::BottomCenter => "bottom-center",
            Anchor::BottomLeft => "bottom-left",
            Anchor::BottomRight => "bottom-right",
        }
    }

    /// Menu label.
    pub fn label(self) -> &'static str {
        match self {
            Anchor::TopCenter => "Top center",
            Anchor::TopLeft => "Top left",
            Anchor::TopRight => "Top right",
            Anchor::BottomCenter => "Bottom center",
            Anchor::BottomLeft => "Bottom left",
            Anchor::BottomRight => "Bottom right",
        }
    }

    /// Next anchor in `ALL`, wrapping around (Ctrl+Alt+P).
    pub fn next(self) -> Anchor {
        let i = Self::ALL.iter().position(|a| *a == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }
}

/// A screen rectangle in physical pixels (same layout as Win32 `RECT`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// Convert device-independent pixels (96 DPI = 1.0) to physical pixels.
pub fn scale(dip: f32, dpi: u32) -> i32 {
    (dip * dpi as f32 / 96.0).round() as i32
}

/// Top-left corner of a `w`×`h` island anchored inside `work` (the monitor's
/// work area, which already excludes the taskbar), `margin` pixels from the edges.
pub fn place(anchor: Anchor, work: Rect, w: i32, h: i32, margin: i32) -> (i32, i32) {
    use Anchor::*;
    let x = match anchor {
        TopLeft | BottomLeft => work.left + margin,
        TopRight | BottomRight => work.right - margin - w,
        TopCenter | BottomCenter => work.left + (work.right - work.left - w) / 2,
    };
    let y = match anchor {
        TopCenter | TopLeft | TopRight => work.top + margin,
        BottomCenter | BottomLeft | BottomRight => work.bottom - margin - h,
    };
    (x, y)
}

/// Where a `w`×`h` island sits inside its `cw`×`ch` canvas so that it hugs
/// the anchored edges and grows away from them: down from the top, up from
/// the bottom, inward from the corners, symmetrically when centered.
pub fn inner_offset(anchor: Anchor, cw: f32, ch: f32, w: f32, h: f32) -> (f32, f32) {
    use Anchor::*;
    let x = match anchor {
        TopLeft | BottomLeft => 0.0,
        TopRight | BottomRight => cw - w,
        TopCenter | BottomCenter => (cw - w) / 2.0,
    };
    let y = match anchor {
        TopCenter | TopLeft | TopRight => 0.0,
        BottomCenter | BottomLeft | BottomRight => ch - h,
    };
    (x, y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn island_hugs_anchored_canvas_edges() {
        let (cw, ch) = (400.0, 200.0);
        let (w, h) = (100.0, 40.0);
        assert_eq!(inner_offset(Anchor::TopCenter, cw, ch, w, h), (150.0, 0.0));
        assert_eq!(inner_offset(Anchor::TopLeft, cw, ch, w, h), (0.0, 0.0));
        assert_eq!(inner_offset(Anchor::TopRight, cw, ch, w, h), (300.0, 0.0));
        assert_eq!(inner_offset(Anchor::BottomCenter, cw, ch, w, h), (150.0, 160.0));
        assert_eq!(inner_offset(Anchor::BottomLeft, cw, ch, w, h), (0.0, 160.0));
        assert_eq!(inner_offset(Anchor::BottomRight, cw, ch, w, h), (300.0, 160.0));
    }

    // 1920×1080 screen with a 48 px taskbar at the bottom.
    const WORK: Rect = Rect { left: 0, top: 0, right: 1920, bottom: 1032 };

    #[test]
    fn places_every_anchor() {
        let cases = [
            (Anchor::TopCenter, (860, 10)),
            (Anchor::TopLeft, (10, 10)),
            (Anchor::TopRight, (1710, 10)),
            (Anchor::BottomCenter, (860, 986)),
            (Anchor::BottomLeft, (10, 986)),
            (Anchor::BottomRight, (1710, 986)),
        ];
        for (anchor, expected) in cases {
            assert_eq!(place(anchor, WORK, 200, 36, 10), expected, "{anchor:?}");
        }
    }

    #[test]
    fn respects_offset_monitor() {
        // Secondary monitor to the left of the primary, with negative coordinates.
        let work = Rect { left: -1280, top: 0, right: 0, bottom: 1024 };
        assert_eq!(place(Anchor::TopRight, work, 100, 30, 8), (-108, 8));
    }

    #[test]
    fn scales_with_dpi() {
        assert_eq!(scale(200.0, 96), 200);
        assert_eq!(scale(200.0, 144), 300);
        assert_eq!(scale(36.0, 192), 72);
        assert_eq!(scale(8.0, 120), 10);
    }

    #[test]
    fn next_cycles_through_all() {
        let mut a = Anchor::TopCenter;
        for _ in 0..Anchor::ALL.len() {
            a = a.next();
        }
        assert_eq!(a, Anchor::TopCenter);
    }
}
