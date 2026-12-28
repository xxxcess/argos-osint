//! The Venture presentation's four triplets, inner relay nuclei and local
//! particle fields. World geometry is shared by the avatar, trace and picker.
use std::f32::consts::TAU;
use std::sync::LazyLock;

use super::{Point, Signal, Source};

pub(super) type World = [f32; 3];
pub(super) const COUNT: usize = 16;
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

// Rest pose from the Venture demo at 27 s (network.js dome.poses,
// divided by its radius of 254). This anchors neighborhoods only. Routes
// and activity still come from actual events. No idle simulation loop.
pub(super) const NODES: [World; COUNT] = [
    [-0.65492, -0.31031, -0.40602],
    [-0.36727, -0.63849, -0.38409],
    [-0.31163, -0.32071, 0.21098],
    [-0.23760, 0.68686, 0.40230],
    [-0.72542, 0.30129, 0.25379],
    [-0.41396, 0.37223, -0.47909],
    [0.28055, -0.70380, -0.31649],
    [0.68807, -0.20854, -0.41611],
    [0.44449, -0.40618, 0.35808],
    [0.64668, 0.12255, 0.23492],
    [0.31001, 0.64050, 0.42863],
    [0.36153, 0.33752, -0.19942],
    [-0.22788, 0.02331, -0.35204],
    [0.02354, -0.26933, 0.43722],
    [0.28384, -0.02287, -0.44015],
    [0.02513, 0.25688, 0.40770],
];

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

pub(crate) fn route(source: Source, signal: Signal, label: &str) -> [usize; 3] {
    let base = source as usize * 3;
    let hash = label
        .bytes()
        .fold(17u32, |h, c| h.wrapping_mul(31).wrapping_add(c as u32));
    let input = base + (hash % 2) as usize;
    let relay = 12 + source as usize;
    match signal {
        Signal::Transfer => [input, base + 1 - input % 3, base + 2],
        Signal::Waiting => [input, base + 2, input],
        Signal::Critical => [base + 1, base + 2, relay],
        Signal::Finding | Signal::Verified if relay != 15 => [base + 2, relay, 15],
        Signal::Process => [input, base + 2, base + 1 - input % 3],
        _ => [input, base + 2, relay],
    }
}
