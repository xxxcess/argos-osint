//! Four source neighborhoods share one primitive order. World geometry
//! is shared by the avatar, active trace, review and picker.
use std::f32::consts::TAU;
use std::sync::LazyLock;

use super::{Point, Signal, Source};

pub(super) type World = [f32; 3];
pub(super) const ROLES: usize = super::formation::ARMS.len();
pub(super) const COUNT: usize = Source::ALL.len() * ROLES;
pub(super) const PARTICLES: usize = 54;

pub(super) fn noise(seed: usize) -> f32 {
    let mut n = (seed as u32).wrapping_add(0x9e3779b9);
    n = (n ^ (n >> 16)).wrapping_mul(0x7feb352d);
    n = (n ^ (n >> 15)).wrapping_mul(0x846ca68b);
    (n ^ (n >> 16)) as f32 / u32::MAX as f32
}

fn distance(a: World, b: World) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1]).hypot(a[2] - b[2])
}

fn contain(p: World) -> World {
    let scale = 0.92 / distance(p, [0.; 3]).max(0.92);
    p.map(|x| x * scale)
}

// Keep the Venture demo's four quadrants. Each has its own association
// point within a short hop of the surrounding primitive populations.
// Within each source, order matches formation::ARMS and Role below.
pub(super) const NODES: [World; COUNT] = [
    // Studio
    [-0.655, -0.310, -0.406],
    [-0.367, -0.638, -0.384],
    [-0.395, -0.342, -0.020],
    [-0.269, -0.477, 0.451],
    [-0.228, -0.013, -0.352],
    // Vigil
    [-0.238, 0.687, 0.402],
    [-0.725, 0.301, 0.254],
    [-0.395, 0.363, 0.017],
    [-0.220, 0.178, 0.467],
    [-0.173, 0.243, -0.420],
    // BBK
    [0.281, -0.704, -0.316],
    [0.688, -0.209, -0.416],
    [0.415, -0.375, -0.010],
    [0.235, -0.292, 0.462],
    [0.284, -0.023, -0.440],
    // Jobs
    [0.647, 0.123, 0.235],
    [0.310, 0.641, 0.429],
    [0.385, 0.345, 0.030],
    [0.362, 0.338, -0.420],
    [0.025, 0.257, 0.408],
];

#[derive(Clone, Copy)]
enum Role {
    Perception,
    Memory,
    Association,
    Prediction,
    Attention,
}

// These are visual roles for the reported operation. A human-readable
// label, batch size or unrelated activity must never move its origin.
pub(crate) fn route(source: Source, signal: Signal) -> [usize; 3] {
    use Role::*;
    let (origin, destination) = match signal {
        Signal::Transfer => (Perception, Memory),
        Signal::Waiting => (Attention, Memory),
        Signal::Process => match source {
            Source::Bbk => (Memory, Prediction),
            Source::Jobs => (Attention, Prediction),
            Source::Studio | Source::Vigil => (Perception, Prediction),
        },
        Signal::Aggregate => (Memory, Prediction),
        Signal::Finding => (Memory, Attention),
        Signal::Verified => (Prediction, Memory),
        Signal::Warning => (Perception, Attention),
        Signal::Critical => (Prediction, Attention),
    };
    [origin, Association, destination].map(|role| source as usize * ROLES + role as usize)
}

pub(super) struct Particle {
    pub point: World,
    pub light: f32,
}

// Diffuse three-dimensional neighborhoods. Each uses a stable sample order
// so increasing event volume adds specks without moving the existing ones.
pub(super) static CLUSTERS: LazyLock<Vec<Vec<Particle>>> = LazyLock::new(|| {
    NODES
        .iter()
        .enumerate()
        .map(|(g, &origin)| {
            (0..PARTICLES)
                .map(|n| {
                    let r = |j| noise((g * PARTICLES + n) * 4 + j);
                    let radius = 0.016 + 0.25 * r(0).powf(0.83);
                    let z = 2. * r(1) - 1.;
                    let radial = radius * (1. - z * z).sqrt();
                    let (s, c) = (r(2) * TAU).sin_cos();
                    let point = contain([
                        origin[0] + radial * c,
                        origin[1] + radial * s,
                        origin[2] + radius * z,
                    ]);
                    Particle { point, light: r(3) }
                })
                .collect()
        })
        .collect()
});

// Pick actual neighbors once in world space. Each of the three junctions
// leads to two more distant grains. Rotation never changes the topology.
pub(super) static FORKS: LazyLock<[[[World; 3]; 3]; COUNT]> = LazyLock::new(|| {
    std::array::from_fn(|id| {
        let [x, y, z] = NODES[id];
        let mut pool: Vec<_> = CLUSTERS[id].iter().map(|p| p.point).collect();
        std::array::from_fn(|i| {
            let angle = TAU * (noise(id) + i as f32 / 3.);
            let depth = (noise(id * 3 + i) - 0.5) * 0.16;
            let mut nearest = |a: f32, r: f32, dz: f32| {
                let goal = [x + r * a.cos(), y + r * a.sin(), z + dz];
                let index = (0..pool.len())
                    .min_by(|&a, &b| distance(pool[a], goal).total_cmp(&distance(pool[b], goal)))
                    .expect("nine distinct grains from a full cluster");
                pool.swap_remove(index)
            };
            [
                nearest(angle, 0.11, depth),
                nearest(angle + 0.28, 0.23, depth + 0.05),
                nearest(angle - 0.28, 0.23, depth - 0.05),
            ]
        })
    })
});

pub(super) struct Camera {
    s: f32,
    c: f32,
}
impl Camera {
    pub fn new(turn: f32) -> Self {
        let (s, c) = (turn - 0.257187).sin_cos();
        Self { s, c }
    }
    pub fn project(&self, [x, y, z]: World) -> (Point, f32) {
        let (x, z) = (x * self.c - z * self.s, x * self.s + z * self.c);
        let (sp, cp) = (-0.206117_f32).sin_cos();
        let (y, z) = (y * cp - z * sp, y * sp + z * cp);
        let k = 0.453 / (1. - z * (254. / 820.));
        ([0.5 + x * k, 0.5 + y * k], z)
    }
}

// The centerline is the exact 3D segment used by the packet. Stratified
// specks stay in place across events, reverse traversal and camera turns.
// These faint, unlit populations carry no event or hit target of their own.
pub(super) struct Groove {
    pub node: usize,
    pub points: Vec<Particle>,
}

pub(super) static GROOVES: LazyLock<Vec<Groove>> = LazyLock::new(|| {
    const GRAINS: usize = 40;
    let mut grooves = Vec::new();
    for source in Source::ALL {
        let base = source as usize * ROLES;
        let center = NODES[base + Role::Association as usize];
        for role in [
            Role::Perception,
            Role::Memory,
            Role::Prediction,
            Role::Attention,
        ] {
            let id = base + role as usize;
            let points = (0..GRAINS)
                .map(|i| {
                    let seed = (id * GRAINS + i) * 5;
                    let t = (i as f32 + noise(seed)) / GRAINS as f32;
                    let spread = if i % 4 == 0 { 0.115 } else { 0.052 };
                    let point = std::array::from_fn(|axis| {
                        center[axis]
                            + (NODES[id][axis] - center[axis]) * t
                            + (noise(seed + axis + 1) - 0.5) * spread
                    });
                    Particle {
                        point: contain(point),
                        light: noise(seed + 4),
                    }
                })
                .collect();
            grooves.push(Groove { node: id, points });
        }
    }
    grooves
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_event_follows_two_populated_short_hops_inside_its_source() {
        for source in Source::ALL {
            let base = source as usize * ROLES;
            for signal in Signal::ALL {
                let [a, b, c] = route(source, signal);
                assert_ne!(a, c);
                assert_eq!(b, base + Role::Association as usize);
                for node in [a, c] {
                    assert_eq!(node / ROLES, source as usize);
                    assert_ne!(node, b);
                    let origin = NODES[node];
                    let center = NODES[b];
                    assert!(distance(origin, center) < 0.58);
                    let groove = GROOVES
                        .chunks_exact(ROLES - 1)
                        .nth(source as usize)
                        .unwrap()
                        .iter()
                        .find(|g| g.node == node)
                        .unwrap();
                    // Every quarter of the line has a nearby population.
                    for t in [0., 0.25, 0.5, 0.75, 1.] {
                        let p = std::array::from_fn(|axis| {
                            origin[axis] + (center[axis] - origin[axis]) * t
                        });
                        assert!(groove.points.iter().any(|g| distance(g.point, p) < 0.055));
                    }
                }
            }
        }
    }
}
