//! 计算亮度和界面动画的过渡值，支持动画中途调整目标。
use std::time::Instant;

pub(super) fn smoothstep(t: f32) -> f32 {
    t * t * (3. - 2. * t)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Motion {
    from: f32,
    pub target: f32,
    start: Option<Instant>,
    ms: f32,
    smooth: bool,
}

impl Motion {
    pub fn snap(&mut self, value: f32) {
        self.from = value;
        self.target = value;
        self.start = None;
    }

    pub fn to(&mut self, value: f32, ms: f32) {
        self.animate(value, ms, false);
    }
    pub fn smooth_to(&mut self, value: f32, ms: f32) {
        self.animate(value, ms, true);
    }
    fn animate(&mut self, value: f32, ms: f32, smooth: bool) {
        if value == self.target {
            return;
        }
        self.from = self.value();
        self.target = value;
        self.ms = ms;
        self.smooth = smooth;
        self.start = Some(Instant::now());
    }

    fn progress(&self) -> f32 {
        self.start.map_or(1., |t| {
            (t.elapsed().as_secs_f32() * 1000. / self.ms).min(1.)
        })
    }

    pub fn brightness(&mut self, target: i32) {
        let distance = (self.value() - target as f32).abs();
        self.smooth_to(target as f32, 150. + distance * 2.7);
    }

    pub fn animated(&self) -> bool {
        self.start.is_some()
    }

    pub fn moving(&self) -> bool {
        self.progress() < 1.
    }

    pub fn value(&self) -> f32 {
        self.sample(self.progress())
    }

    fn sample(&self, t: f32) -> f32 {
        let ease = if self.smooth {
            smoothstep(t)
        } else {
            1. - (1. - t).powi(3)
        };
        self.from + (self.target - self.from) * ease
    }
}

#[test]
fn reverses_without_jumping_to_endpoint() {
    let mut m = Motion::default();
    m.to(1., 180.);
    m.start = Some(Instant::now() - std::time::Duration::from_millis(60));
    let before = m.value();
    m.to(0., 140.);
    assert!((before - m.from).abs() < 0.05);
    assert!(m.from > 0. && m.from < 1.);
}

#[test]
fn switch_initial_state_and_midpoint_reversal() {
    let mut m = Motion::default();
    m.snap(1.);
    assert_eq!(m.value(), 1.);
    assert!(!m.moving());
    m.smooth_to(0., 240.);
    m.start = Some(Instant::now() - std::time::Duration::from_millis(120));
    m.smooth_to(1., 240.);
    assert!((m.from - 0.5).abs() < 0.05);
    assert_eq!(m.target, 1.);
}

#[test]
fn brightness_steps_are_monotonic_and_reach_both_ends() {
    for (a, b) in [(0, 100), (95, 10), (10, 15)] {
        let mut m = Motion::default();
        m.snap(a as f32);
        m.brightness(b);
        assert_eq!(m.sample(0.), a as f32);
        let mut prev = m.sample(0.);
        for tick in 1..=100 {
            let level = m.sample(tick as f32 / 100.);
            assert!((level - prev) * (b - a) as f32 >= 0.);
            prev = level;
        }
        assert_eq!(prev, b as f32);
    }
}
