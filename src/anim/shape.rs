//! The island's animated size and the modes it morphs between.
//! All sizes are in logical pixels (DIPs).

use super::spring::Spring;

/// How the island is currently presented.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Small resting shape.
    Idle,
    /// Wider, same height: a live activity at a glance.
    Compact,
    /// Large card with full controls.
    Expanded,
    /// Wide, medium-height banner for an incoming notification.
    Notice,
}

/// Extra size while the cursor is over a collapsed island.
const HOVER_GROW: (f32, f32) = (8.0, 2.0);

/// Target size for a mode, given the configured idle size.
pub fn size_for(mode: Mode, base_w: f32, base_h: f32, hovered: bool) -> (f32, f32) {
    let (w, h) = match mode {
        Mode::Idle => (base_w, base_h),
        Mode::Compact => (base_w * 1.6, base_h),
        Mode::Expanded => ((base_w * 1.9).max(360.0), (base_h * 4.5).max(150.0)),
        Mode::Notice => ((base_w * 1.9).max(360.0), (base_h * 2.2).max(72.0)),
    };
    if hovered && mode != Mode::Expanded {
        (w + HOVER_GROW.0, h + HOVER_GROW.1)
    } else {
        (w, h)
    }
}

/// The fixed window canvas: the expanded size plus headroom for overshoot.
pub fn canvas_size(base_w: f32, base_h: f32) -> (f32, f32) {
    let (w, h) = size_for(Mode::Expanded, base_w, base_h, false);
    (w * 1.12 + 8.0, h * 1.12 + 8.0)
}

// Tuning: width is slightly softer than height so the island "stretches" then fills.
const STIFFNESS_W: f32 = 260.0;
const STIFFNESS_H: f32 = 300.0;
/// Growing bounces a little; shrinking glides in without undershoot.
const GROW_RATIO: f32 = 0.68;
const SHRINK_RATIO: f32 = 1.0;

#[derive(Debug, Clone, Copy)]
pub struct IslandShape {
    w: Spring,
    h: Spring,
}

impl IslandShape {
    pub fn new(w: f32, h: f32) -> Self {
        IslandShape {
            w: Spring::new(w, STIFFNESS_W, SHRINK_RATIO),
            h: Spring::new(h, STIFFNESS_H, SHRINK_RATIO),
        }
    }

    pub fn set_target(&mut self, w: f32, h: f32) {
        let ratio = |s: &Spring, t: f32| if t > s.value { GROW_RATIO } else { SHRINK_RATIO };
        let (rw, rh) = (ratio(&self.w, w), ratio(&self.h, h));
        self.w.retarget(w, rw);
        self.h.retarget(h, rh);
    }

    /// Restart from a `w` by `h` shape (keeping the target), so the island
    /// grows into place instead of gliding there.
    pub fn start_from(&mut self, w: f32, h: f32) {
        for (s, v) in [(&mut self.w, w), (&mut self.h, h)] {
            s.value = v;
            s.velocity = 0.0;
        }
        let (tw, th) = (self.w.target, self.h.target);
        self.set_target(tw, th);
    }

    pub fn step(&mut self, dt: f32) {
        self.w.step(dt);
        self.h.step(dt);
    }

    pub fn settled(&self) -> bool {
        self.w.settled() && self.h.settled()
    }

    pub fn snap(&mut self) {
        self.w.snap();
        self.h.snap();
    }

    pub fn size(&self) -> (f32, f32) {
        (self.w.value, self.h.value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Animate to `mode`, returning the largest size seen and the final shape.
    fn animate(shape: &mut IslandShape, mode: Mode) -> (f32, f32) {
        let (tw, th) = size_for(mode, 200.0, 36.0, false);
        shape.set_target(tw, th);
        let (mut mw, mut mh) = (0.0f32, 0.0f32);
        for _ in 0..120 {
            shape.step(1.0 / 60.0);
            let (w, h) = shape.size();
            mw = mw.max(w);
            mh = mh.max(h);
        }
        (mw, mh)
    }

    #[test]
    fn expand_overshoot_fits_in_canvas() {
        let mut s = IslandShape::new(200.0, 36.0);
        let (mw, mh) = animate(&mut s, Mode::Expanded);
        let (cw, ch) = canvas_size(200.0, 36.0);
        assert!(mw < cw && mh < ch, "{mw}x{mh} exceeds {cw}x{ch}");
        assert!(s.settled());
    }

    #[test]
    fn collapse_does_not_undershoot() {
        let mut s = IslandShape::new(200.0, 36.0);
        animate(&mut s, Mode::Expanded);
        s.set_target(200.0, 36.0);
        for _ in 0..120 {
            s.step(1.0 / 60.0);
            let (w, h) = s.size();
            assert!(w >= 200.0 - 0.05 && h >= 36.0 - 0.05, "undershot to {w}x{h}");
        }
        assert!(s.settled());
    }

    #[test]
    fn modes_grow_in_order() {
        let idle = size_for(Mode::Idle, 200.0, 36.0, false);
        let compact = size_for(Mode::Compact, 200.0, 36.0, false);
        let expanded = size_for(Mode::Expanded, 200.0, 36.0, false);
        assert!(idle.0 < compact.0 && compact.0 < expanded.0);
        assert_eq!(idle.1, compact.1);
        assert!(expanded.1 > compact.1);
    }

    #[test]
    fn notice_is_between_compact_and_expanded() {
        let compact = size_for(Mode::Compact, 200.0, 36.0, false);
        let notice = size_for(Mode::Notice, 200.0, 36.0, false);
        let expanded = size_for(Mode::Expanded, 200.0, 36.0, false);
        assert!(compact.1 < notice.1 && notice.1 < expanded.1);
        assert_eq!(notice.0, expanded.0);
    }

    #[test]
    fn hover_only_affects_collapsed_modes() {
        assert!(size_for(Mode::Idle, 200.0, 36.0, true).0 > 200.0);
        assert_eq!(
            size_for(Mode::Expanded, 200.0, 36.0, true),
            size_for(Mode::Expanded, 200.0, 36.0, false)
        );
    }
}
