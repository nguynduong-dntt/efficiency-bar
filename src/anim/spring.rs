//! A damped harmonic spring (unit mass), integrated with small fixed
//! sub-steps so it behaves the same at 60 Hz, 144 Hz, or after a hitch.

/// Integration sub-step, in seconds.
const SUBSTEP: f32 = 1.0 / 480.0;
/// Longest frame we simulate; anything longer (e.g. after sleep) is clamped.
const MAX_DT: f32 = 0.1;

#[derive(Debug, Clone, Copy)]
pub struct Spring {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
    stiffness: f32,
    damping: f32,
}

impl Spring {
    /// A spring at rest at `value`. `ratio` is the damping ratio:
    /// < 1 overshoots (bouncy), 1 is critically damped (no overshoot).
    pub fn new(value: f32, stiffness: f32, ratio: f32) -> Self {
        let mut s = Spring { value, velocity: 0.0, target: value, stiffness, damping: 0.0 };
        s.set_ratio(ratio);
        s
    }

    fn set_ratio(&mut self, ratio: f32) {
        self.damping = 2.0 * ratio * self.stiffness.sqrt();
    }

    /// Move toward a new target with the given damping ratio, keeping the
    /// current velocity so interrupted animations stay continuous.
    pub fn retarget(&mut self, target: f32, ratio: f32) {
        self.target = target;
        self.set_ratio(ratio);
    }

    pub fn step(&mut self, dt: f32) {
        let mut remaining = dt.clamp(0.0, MAX_DT);
        while remaining > 0.0 {
            let h = remaining.min(SUBSTEP);
            let accel = -self.stiffness * (self.value - self.target) - self.damping * self.velocity;
            // Semi-implicit Euler: stable for stiff springs at small steps.
            self.velocity += accel * h;
            self.value += self.velocity * h;
            remaining -= h;
        }
    }

    /// Close enough to the target (within 0.05 units, barely moving) to stop animating.
    pub fn settled(&self) -> bool {
        (self.value - self.target).abs() < 0.05 && self.velocity.abs() < 0.5
    }

    /// Jump exactly to the target and stop.
    pub fn snap(&mut self) {
        self.value = self.target;
        self.velocity = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run 0 → 100 for `secs` at 60 Hz; return (max value seen, final spring).
    fn run(ratio: f32, secs: f32) -> (f32, Spring) {
        let mut s = Spring::new(0.0, 300.0, ratio);
        s.retarget(100.0, ratio);
        let mut max = f32::MIN;
        for _ in 0..(secs * 60.0) as usize {
            s.step(1.0 / 60.0);
            max = max.max(s.value);
        }
        (max, s)
    }

    #[test]
    fn critically_damped_never_overshoots() {
        let (max, s) = run(1.0, 2.0);
        assert!(max <= 100.0 + 1e-3, "overshot to {max}");
        assert!(s.settled());
    }

    #[test]
    fn underdamped_overshoots_a_little() {
        let (max, s) = run(0.68, 2.0);
        assert!(max > 101.0 && max < 110.0, "overshoot {max}");
        assert!(s.settled());
    }

    #[test]
    fn settles_within_a_second() {
        for ratio in [0.68, 1.0] {
            let (_, s) = run(ratio, 1.0);
            assert!(s.settled(), "ratio {ratio} not settled: {s:?}");
        }
    }

    #[test]
    fn huge_frame_is_clamped_and_stable() {
        let mut s = Spring::new(0.0, 300.0, 0.68);
        s.retarget(100.0, 0.68);
        for _ in 0..50 {
            s.step(10.0);
        }
        assert!(s.value.is_finite() && s.settled());
    }

    #[test]
    fn frame_rate_independent() {
        let mut a = Spring::new(0.0, 300.0, 0.68);
        let mut b = a;
        a.retarget(100.0, 0.68);
        b.retarget(100.0, 0.68);
        for _ in 0..30 {
            a.step(1.0 / 60.0);
        }
        for _ in 0..72 {
            b.step(1.0 / 144.0);
        }
        assert!((a.value - b.value).abs() < 0.5, "{} vs {}", a.value, b.value);
    }
}
