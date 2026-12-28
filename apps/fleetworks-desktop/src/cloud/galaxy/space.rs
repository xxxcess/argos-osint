//! The Venture presentation's four triplets, inner relay nuclei and local
//! particle branches. World geometry is shared by the avatar, trace and picker.
use std::f32::consts::{PI, TAU};
use std::sync::LazyLock;

use super::{Point, Signal, Source};

pub(super) type World = [f32; 3];
pub(super) const COUNT: usize = 16;
pub(super) const SAMPLES: usize = 24;
pub(super) const PARTICLES: usize = 74;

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
    pub parent: usize,
    pub light: f32,
}

// Allocate and find nearest neighbours once. Prefixes stay connected as volume rises.
pub(super) static CLUSTERS: LazyLock<Vec<Vec<Particle>>> = LazyLock::new(|| {
    NODES
        .iter()
        .enumerate()
        .map(|(g, &origin)| {
            let mut local: Vec<Particle> = Vec::with_capacity(PARTICLES);
            local.push(Particle {
                point: origin,
                parent: 0,
                light: 1.,
            });
            for n in 1..PARTICLES {
                let r = |j| noise((g * PARTICLES + n) * 8 + j);
                let d = 0.009 + 0.183 * r(0).powf(1.35);
                let a =
                    noise(g) * TAU + (r(1) * 7.).floor() * TAU / 7. + 0.57 * (r(2) - 0.5) + d * 3.3;
                let point = contain([
                    origin[0] + d * (a.cos() + 0.57 * (r(3) - 0.5)),
                    origin[1] + d * (0.76 * a.sin() + 0.55 * (r(4) - 0.5)),
                    origin[2] + d * (r(5) - 0.5) * 1.32,
                ]);
                let parent = (0..n)
                    .min_by(|&a, &b| {
                        distance(local[a].point, point).total_cmp(&distance(local[b].point, point))
                    })
                    .unwrap_or(0);
                local.push(Particle {
                    point,
                    parent,
                    light: r(6),
                });
            }
            local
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

// The strand is canonical per undirected pair. Reversals use the exact same
// coordinates. Sample the curved fibre in 3D before applying perspective.
fn strand(i: usize, j: usize) -> [World; SAMPLES + 1] {
    let a = NODES[i];
    let b = NODES[j];
    let phi = (i * COUNT + j) as f32 * 2.399;
    let span = distance(a, b);
    let bend = (span * 0.19).min(37. / 254.);
    let mut pts = std::array::from_fn(|k| {
        if k == 0 {
            return a;
        }
        if k == SAMPLES {
            return b;
        }
        let t = k as f32 / SAMPLES as f32;
        let [x, y, z]: World = std::array::from_fn(|n| a[n] + (b[n] - a[n]) * t);
        let h = (PI * t).sin() * bend;
        // Sample the same flow field as the resting pose. A fixed phase
        // means a return journey retraces the same curve even after a drag.
        contain([
            x + h * (0.67 * phi.sin() + 0.5 * (y * 8.128 + 6.75).cos()),
            y + h * (0.79 * phi.cos() + 0.46 * (z * 5.842 + 7.02).sin()),
            z + h * (x * 5.588 + phi + 4.05).sin(),
        ])
    });
    for _ in 0..4 {
        for k in 1..SAMPLES {
            let mut p = pts[k];
            for (d, v) in p.iter_mut().enumerate() {
                *v += 0.27 * (pts[k - 1][d] + pts[k + 1][d] - 2. * *v);
            }
            for (other, &hub) in NODES.iter().enumerate() {
                if other == i || other == j {
                    continue;
                }
                let pressure = (1. - (distance(p, hub) / 0.28).powi(2)).max(0.).powi(2) * 0.52;
                for d in 0..3 {
                    p[d] += (p[d] - hub[d]) * pressure;
                }
            }
            pts[k] = contain(p);
        }
    }
    pts
}

static STRANDS: LazyLock<Vec<[World; SAMPLES + 1]>> = LazyLock::new(|| {
    (1..COUNT)
        .flat_map(|j| (0..j).map(move |i| strand(i, j)))
        .collect()
});

pub(super) fn project_edge(camera: &Camera, a: usize, b: usize) -> [Point; SAMPLES + 1] {
    let j = a.max(b);
    let strand = &STRANDS[j * (j - 1) / 2 + a.min(b)];
    std::array::from_fn(|i| {
        camera
            .project(strand[if a < b { i } else { SAMPLES - i }])
            .0
    })
}
