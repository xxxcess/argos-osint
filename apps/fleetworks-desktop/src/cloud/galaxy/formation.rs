//! Idle arms and the active sphere share particle identities. They illustrate
//! the five primitives, independently of which operation a real event encodes.
use super::space::{noise, Camera, World};
use super::{bloom, canvas, dot, layer};
use crate::theme;
use rune::{Cycle, El, LineCap};
use std::f32::consts::TAU;
use std::sync::LazyLock;

pub(in crate::cloud) const ARMS: [(&str, &str); 5] = [
    ("Perception", "#42e5ee"),
    ("Memory", "#839bff"),
    ("Association", "#e083ff"),
    ("Prediction", "#ffbe68"),
    ("Attention", "#54efaf"),
];

const DURATION: f64 = 0.72;
pub(in crate::cloud) const KICKOFF: f64 = 0.36;
const STEPS: usize = 32;
const DUST: usize = STEPS * 5;

#[derive(Default)]
pub(in crate::cloud) struct Formation {
    sphere: bool,
    start: f64,
    from: f32,
    pub(in crate::cloud) amount: f32,
}

impl Formation {
    /// Only the first move from fully idle fans out. Reversals in flight,
    /// Still, lost focus and reduced motion never restart the entrance.
    pub(in crate::cloud) fn kickoff_remaining(&self, now: f64) -> f64 {
        if self.sphere && self.from == 0. && self.amount < 1. {
            (self.start + KICKOFF - now).clamp(0., KICKOFF)
        } else {
            0.
        }
    }

    /// Travel between two fixed poses, reversing from the last drawn pose if
    /// new activity interrupts the return. No simulation runs at either end.
    pub(in crate::cloud) fn update(
        &mut self,
        now: f64,
        active: bool,
        animate: bool,
    ) -> (bool, Option<f64>) {
        let prior = self.amount;
        let goal = if active { 1. } else { 0. };
        if self.sphere != active {
            self.from = prior;
            self.start = now;
            self.sphere = active;
        }
        if !animate {
            self.amount = goal;
            self.from = goal;
        } else if self.amount != goal {
            let progress = ((now - self.start) / DURATION).clamp(0., 1.) as f32;
            let eased = progress * progress * (3. - 2. * progress);
            self.amount = if progress >= 1. {
                goal
            } else {
                self.from + (goal - self.from) * eased
            };
        }
        (
            prior != self.amount,
            (self.amount != goal).then_some(now + 1. / 30.),
        )
    }
}

fn spiral(arm: usize, u: f32, jitter: f32, lift: f32) -> World {
    let radius = 0.91 * u;
    let angle = TAU * arm as f32 / ARMS.len() as f32 + 4.7 * u + jitter;
    let (s, c) = angle.sin_cos();
    // Tilt a disk into the camera. Height jitter widens the outer dust lanes.
    let (x, y) = (radius * c, radius * s);
    [x, y * 0.88 - lift * 0.475, y * 0.475 + lift * 0.88]
}

struct Particle {
    disk: World,
    ball: World,
    light: f32,
}

impl Particle {
    fn at(&self, amount: f32) -> World {
        std::array::from_fn(|i| self.disk[i] + (self.ball[i] - self.disk[i]) * amount)
    }
}

static PARTICLES: LazyLock<Vec<Vec<Particle>>> = LazyLock::new(|| {
    (0..ARMS.len())
        .map(|arm| {
            (0..DUST)
                .map(|i| {
                    let seed = (arm * DUST + i) * 8;
                    let u = (i as f32 + 0.5) / DUST as f32;
                    let width = if i % 4 == 0 { 0.90 } else { 0.46 };
                    let disk = spiral(
                        arm,
                        u,
                        width * (noise(seed) - 0.5),
                        u.sqrt() * (noise(seed + 1) - 0.5) * width * 0.32,
                    );
                    let z = 2. * noise(seed + 2) - 1.;
                    let (s, c) = (TAU * noise(seed + 3)).sin_cos();
                    let d = (1. - z * z).sqrt();
                    let radius = 0.92 * noise(seed + 4).cbrt();
                    let ball = [d * c * radius, d * s * radius, z * radius];
                    Particle {
                        disk,
                        ball,
                        light: noise(seed + 5),
                    }
                })
                .collect()
        })
        .collect()
});

fn feed(arm: usize, step: usize) -> Cycle {
    // Radius increases with step. Decreasing the phase makes the outer
    // highlights lead the inner ones on the same bounded paint clock.
    Cycle {
        period: 3.8,
        phase: (STEPS - step) as f32 / STEPS as f32 + arm as f32 * 0.11,
        stops: &[(0., 0.), (0.055, 1.), (0.12, 0.24), (0.25, 0.), (1., 0.)],
        still: 0.,
        fps: 20.,
    }
}

pub(super) fn draw(
    mut sky: El,
    camera: &Camera,
    amount: f32,
    side: f32,
    small: bool,
    animate: bool,
) -> El {
    let mut stars = layer();
    let scale = (side / 310.).clamp(0.59, 1.6);
    let disk = 1. - amount;
    for (arm, (_, hex)) in ARMS.into_iter().enumerate() {
        let tint = theme::hex(hex);
        // The miniature rail icon needs a hairline spine at this scale.
        // In the panel only dust and a travelling pool of light define each arm.
        if small && disk > 0. {
            let mut last = [0.5; 2];
            for step in 1..=STEPS {
                let u = step as f32 / STEPS as f32;
                let p = camera.project(spiral(arm, u, 0., 0.)).0;
                stars = stars.line(
                    last,
                    p,
                    1.,
                    LineCap::Round,
                    tint.alpha(0.87 * disk * (1. - u * u * 0.89)),
                );
                last = p;
            }
        } else if !small && animate && amount == 0. {
            for step in 1..=STEPS {
                let u = step as f32 / STEPS as f32;
                let p = camera.project(spiral(arm, u, 0., 0.)).0;
                sky = sky.child(
                    bloom(p, (6. + 9. * u) * scale, side, tint, 0.54).cycle(feed(arm, step)),
                );
            }
        }
        for particle in PARTICLES[arm].iter().step_by(if small { 10 } else { 1 }) {
            let (p, z) = camera.project(particle.at(amount));
            let shine = particle.light.powi(6);
            let intensity = (0.55 + 0.44 * particle.light) * (1. + z * 0.5) * (0.26 + disk * 0.74);
            let width = scale * (1.03 + shine * 1.43);
            if !small && shine > 0.55 {
                stars = dot(stars, p, width * 2.7, tint.alpha(intensity * 0.09));
            }
            stars = dot(stars, p, width, tint.alpha(intensity.min(1.)));
        }
    }
    sky = sky.child(canvas(stars, side));
    // Let the existing idle glow recede in place as the source emerges.
    // It sends no rays into the cloud and never brightens during the opening.
    let afterglow = (1. - amount * 4.).max(0.);
    if afterglow > 0. {
        for (size, color, power) in [
            (0.19, "#d4a5ff", 0.58),
            (0.092, "#ffba65", 0.87),
            (0.038, "#fffaeb", 1.),
        ] {
            sky = sky.child(bloom(
                [0.5; 2],
                side * size,
                side,
                theme::hex(color),
                afterglow * power,
            ));
        }
    }
    sky
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_and_volume_survive_rotation_and_blending() {
        for (arm, lane) in PARTICLES.iter().enumerate() {
            assert_eq!(spiral(arm, 0., 0., 0.), [0.; 3]);
            assert!(lane.iter().any(|p| p.ball[2] > 0.65));
            assert!(lane.iter().any(|p| p.ball[2] < -0.65));
            for p in lane {
                assert_eq!(p.at(0.), p.disk);
                for amount in [0., 0.25, 0.5, 0.75, 1.] {
                    let world = p.at(amount);
                    assert!(world.iter().map(|x| x * x).sum::<f32>() <= 0.921_f32.powi(2));
                    for angle in [0., 0.7, 2.8] {
                        let (xy, _) = Camera::new(angle).project(world);
                        assert!(super::super::distance([0.5; 2], xy) < 0.47);
                    }
                }
            }
            let arrival = |i| feed(arm, i).phase;
            assert!(arrival(STEPS) < arrival(STEPS / 2) && arrival(STEPS / 2) < arrival(1));
        }
    }

    #[test]
    fn kickoff_only_runs_once_on_entry_from_rest() {
        let mut pose = Formation::default();
        assert_eq!(pose.kickoff_remaining(0.), 0.);
        pose.update(0., true, true);
        assert_eq!(pose.kickoff_remaining(0.), KICKOFF);
        pose.update(0.4, true, true);
        assert_eq!(pose.kickoff_remaining(0.4), 0.);
        pose.update(0.4, false, true);
        pose.update(0.5, true, true);
        assert_eq!(pose.kickoff_remaining(0.5), 0.);
        pose.update(1., false, false);
        pose.update(2., true, false);
        assert_eq!(pose.kickoff_remaining(2.), 0.);
        pose.update(2.1, false, false);
        pose.update(3., true, true);
        assert!(pose.kickoff_remaining(3.) > 0.);
    }

    #[test]
    fn finite_reversible_motion_snaps_when_disabled() {
        let mut pose = Formation::default();
        assert_eq!(pose.update(0., false, true), (false, None));
        assert!(pose.update(1., true, true).1.is_some());
        assert!(pose.update(1.36, true, true).0);
        assert!((pose.amount - 0.5).abs() < 0.001);
        let middle = pose.amount;
        pose.update(1.36, false, true);
        assert_eq!(pose.amount, middle);
        pose.update(1.65, false, true);
        assert!(pose.amount > 0. && pose.amount < middle);
        assert_eq!(pose.update(2.2, false, true), (true, None));
        assert_eq!(pose.update(3., true, false), (true, None));
        assert_eq!(pose.amount, 1.);
        assert_eq!(pose.update(4., false, false), (true, None));
        assert_eq!(pose.amount, 0.);
    }
}
