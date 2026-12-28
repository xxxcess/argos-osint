//! A bounded projection of a sparse spiral and four neighborhoods. Both
//! surfaces and pointer picking use identical node IDs and projected edges.
use std::f32::consts::TAU;
use std::sync::LazyLock;

use rune::Color;
use rune::El;
use rune::LineCap;
use rune::Shape;

use super::{Cloud, Event, Pick, Signal, Source};
use crate::theme;
use crate::State;

type Point = [f32; 2];
const COUNT: usize = 128;
const POOL: usize = 30;
static NODES: LazyLock<[[f32; 3]; COUNT]> = LazyLock::new(|| {
    std::array::from_fn(|i| {
        let sample = |salt: usize| {
            let n = (i * 47 + salt * 191) as f32;
            ((n * 12.9898).sin() * 4375.5).abs().fract() - 0.5
        };
        let r = (i % POOL) as f32 / POOL as f32;
        if i >= 120 {
            return [sample(0) * 0.2, sample(1) * 0.2, sample(2) * 0.2];
        }
        let angle = TAU * (i / POOL) as f32 / 4.0 + 0.52 + sample(2) * 1.22 + 0.54 * r;
        let radius = 0.25 + 0.64 * r;
        [
            radius * angle.cos(),
            radius * angle.sin(),
            sample(1) * (1.3 - r * 0.55),
        ]
    })
});

pub(super) fn route(source: Source, signal: Signal, label: &str) -> [usize; 6] {
    let base = source as usize * POOL;
    let hash = label.bytes().fold(17usize, |acc, v| {
        acc.wrapping_mul(31).wrapping_add(v as usize)
    });
    let node = |layer: usize| base + layer * 6 + ((hash >> (layer * 3)) % 6);
    let mut route = [
        node(4),
        node(3),
        node(2),
        node(1),
        node(0),
        120 + signal as usize,
    ];
    match signal {
        Signal::Waiting => {
            route[4] = route[2];
            route[5] = route[1];
        }
        Signal::Critical | Signal::Warning => route.reverse(),
        _ => {}
    }
    route
}

fn project([x, y, z]: [f32; 3], turn: f32) -> (Point, f32) {
    let (s, c) = turn.sin_cos();
    let (x, z) = (x * c - z * s, x * s + z * c);
    let scale = 0.47 / (1. - z * 0.19);
    ([0.5 + x * scale, 0.5 + y * scale], z)
}
fn dot(shape: Shape, [x, y]: Point, width: f32, color: Color) -> Shape {
    shape.line([x, y], [x + 0.0003, y], width, LineCap::Round, color)
}
fn segment(p: Point, a: Point, b: Point) -> f32 {
    let [x, y] = [b[0] - a[0], b[1] - a[1]];
    let t = (((p[0] - a[0]) * x + (p[1] - a[1]) * y) / (x * x + y * y).max(0.000001)).clamp(0., 1.);
    (p[0] - a[0] - x * t).hypot(p[1] - a[1] - y * t)
}

fn event_visible(cloud: &Cloud, e: Event, now: f64, small: bool) -> bool {
    if !small {
        if let Some(target) = cloud.selected {
            return e.id == target.id;
        }
        if let Some(pick) = cloud.picked {
            return pick.matches(e);
        }
        if let Some(signal) = cloud.filter {
            return signal == e.signal;
        }
    }
    now - e.at < super::RECENT
        && !cloud
            .lanes
            .iter()
            .any(|l| l.pending.iter().any(|item| item.id == e.id))
}

fn pick(cloud: &Cloud, now: f64, point: Point, side: f32) -> Option<Pick> {
    let mut closest = 7. / side;
    let mut found = None;
    for e in cloud
        .events
        .iter()
        .rev()
        .filter(|e| event_visible(cloud, **e, now, false))
        .take(32)
    {
        for pair in e.route.windows(2) {
            let a = project(NODES[pair[0]], cloud.turn).0;
            let b = project(NODES[pair[1]], cloud.turn).0;
            let d = segment(point, a, b);
            if d < closest {
                closest = d;
                found = Some(if segment(point, a, a) < 5. / side {
                    Pick::Node(pair[0])
                } else if segment(point, b, b) < 5. / side {
                    Pick::Node(pair[1])
                } else {
                    Pick::Edge(pair[0], pair[1])
                });
            }
        }
    }
    found
}

pub(super) fn sphere(state: &State, side: f32, small: bool) -> El {
    let cloud = &state.cloud;
    let turn = if small { 0. } else { cloud.turn };
    let points = NODES.map(|p| project(p, turn));
    let reviewing =
        !small && (cloud.selected.is_some() || cloud.picked.is_some() || cloud.filter.is_some());
    let mut bg = Shape::new().view_box(1., 1.);
    let frost = theme::hex("#a5cfff");
    let mut sky = rune::el()
        .size(side, side)
        .radius(side / 2.)
        .fill(theme::hex("#091527"));
    let mut halo = Shape::new().view_box(1., 1.);
    let rings = if small { 1 } else { 3 };
    let segments = if small { 24 } else { 48 };
    for layer in 1..=rings {
        let radius = 0.5 - layer as f32 * 0.008;
        let ring: Vec<_> = (0..=segments)
            .map(|i| {
                let angle = TAU * i as f32 / segments as f32;
                [0.5 + radius * angle.cos(), 0.5 + radius * angle.sin()]
            })
            .collect();
        halo = halo.stroke(
            ring,
            if layer == 1 { 0.9 } else { side * 0.012 },
            frost.alpha(if layer == 1 { 0.29 } else { 0.04 }),
        );
    }
    let canvas = |shape| {
        rune::canvas(shape)
            .absolute(0., 0.)
            .size(side, side)
            .inert()
            .a11y_hidden()
    };
    sky = sky.child(canvas(halo));
    let idle = !reviewing
        && cloud
            .events
            .back()
            .is_none_or(|e| state.clock - e.at >= super::RECENT);
    let density = if small { 40 } else { 156 };
    // The resting spiral does not ask Rune for frames.
    for i in 0..density {
        let t = (i as f32 + 0.5) / density as f32;
        let r = t.powf(1.4) * 0.467;
        let a = t * 6.4 + (i % 3) as f32 * TAU / 3. + (i as f32 * 24.4).sin() * 0.19;
        let (u, v) = (a.cos() * r, a.sin() * r * 0.66);
        let pos = [0.5 + u * 0.88 + v * 0.46, 0.5 + v * 0.88 - u * 0.46];
        let alpha = if idle { 0.85 - t * 0.54 } else { 0.22 };
        bg = dot(
            bg,
            pos,
            if i % 7 == 0 { 1.7 } else { 0.9 },
            frost.alpha(alpha),
        );
    }
    if !idle {
        for (i, (point, z)) in points.iter().enumerate() {
            if !small || i % 3 == 0 {
                bg = dot(
                    bg,
                    *point,
                    1.35 + z * 0.65,
                    frost.alpha(if reviewing { 0.12 } else { 0.44 + 0.24 * z }),
                );
            }
        }
    }
    let mut paths = Shape::new().view_box(1., 1.);
    let mut lights = Shape::new().view_box(1., 1.);
    let strokes = |e: Event| e.route.map(|n| points[n].0);
    let mut hits = [0u8; COUNT];
    let mut recent = cloud
        .events
        .iter()
        .rev()
        .copied()
        .filter(|e| event_visible(cloud, *e, state.clock, small))
        .take(if small { 10 } else { 32 })
        .collect::<Vec<_>>();
    if !small {
        if let Some(e) = cloud.selected {
            recent = vec![e];
        }
    }
    for e in recent {
        let live = &cloud.lanes[e.source as usize].pulse;
        if !reviewing && live.as_ref().is_some_and(|p| p.event.id == e.id) {
            continue;
        }
        let weight = if reviewing {
            1.
        } else {
            (1. - ((state.clock - e.at) / super::RECENT) as f32).clamp(0.07, 1.)
        };
        let color = e.signal.color();
        let heat = hits[e.route[0]].min(3) as f32;
        let alpha = if reviewing {
            0.82
        } else {
            (0.42 + heat * 0.08) * weight
        };
        paths = paths.stroke(
            strokes(e),
            if small { 0.8 } else { 1.3 + heat * 0.2 },
            color.alpha(alpha),
        );
        for id in e.route {
            hits[id] += 1;
            if hits[id] > 1 {
                continue;
            }
            let size = if small {
                1.65
            } else {
                3. + points[id].1 + (e.units.max(1).ilog2().min(20) as f32) * 0.08
            };
            if !small {
                for (radius, alpha) in [(6., 0.025), (3.2, 0.08), (1.8, 0.18)] {
                    lights = dot(
                        lights,
                        points[id].0,
                        size * radius,
                        color.alpha(weight * alpha),
                    );
                }
                // More observed work recruits nearby particles. No extra links.
                for k in 0..e.units.max(1).ilog2().min(12) {
                    let angle = (k + id as u32) as f32 * 2.4;
                    let d = 0.013 + k as f32 * 0.002;
                    lights = dot(
                        lights,
                        [
                            points[id].0[0] + d * angle.cos(),
                            points[id].0[1] + d * angle.sin(),
                        ],
                        1.,
                        color.alpha(0.58 * weight),
                    );
                }
            }
            lights = dot(lights, points[id].0, size, color.alpha(weight * 0.97));
        }
    }
    sky = sky
        .child(canvas(bg))
        .child(canvas(paths))
        .child(canvas(lights));
    if !reviewing {
        for pulse in cloud.lanes.iter().filter_map(|lane| lane.pulse.as_ref()) {
            let e = pulse.event;
            let color = e.signal.color();
            let width = if small {
                1.2
            } else {
                1.9 + e.units.max(1).ilog2().min(20) as f32 * 0.05
            };
            let track = |w, c| canvas(Shape::new().view_box(1., 1.).stroke(strokes(e), w, c));
            sky = sky
                .child(track(width, color.alpha(0.86)).live_trim(&pulse.trail))
                .child(track(width * 3.4, color.alpha(0.36)).live_trim(&pulse.spark))
                .child(track(width * 1.45, theme::hex("#f8fdff")).live_trim(&pulse.spark));
        }
    }
    if small {
        return sky.inert().a11y_hidden();
    }
    sky.key("cloud-projection")
        .role("img")
        .label("Neural cloud · Drag to rotate or select a highlighted connection")
        .on_drag(|state: &mut State, drag, tx| {
            let cloud = &mut state.cloud;
            match drag.phase {
                rune::Phase::Down => drag.data = cloud.turn,
                rune::Phase::Move => cloud.turn = drag.data + drag.dx * 0.012,
                rune::Phase::Up if drag.cancelled() => cloud.turn = drag.data,
                rune::Phase::Up if drag.dx.hypot(drag.dy) < 4. => {
                    let hit = pick(
                        cloud,
                        state.clock,
                        [drag.x / drag.w, drag.y / drag.h],
                        drag.w,
                    );
                    cloud.reset_selection();
                    cloud.picked = hit;
                    tx.scroll_to("cloud-list", 0., 0.);
                }
                _ => {}
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rotated_node_retrieves_only_events_touching_it() {
        let mut cloud = Cloud::default();
        for source in [Source::Studio, Source::Vigil, Source::Studio] {
            cloud.record(source, Signal::Process, "Sampling", 1, 0.);
        }
        cloud.advance(0., false);
        cloud.turn = 0.65;
        let first = cloud.events[0].route[0];
        let point = project(NODES[first], cloud.turn).0;
        let hit = pick(&cloud, 0., point, 240.).unwrap();
        let matching = cloud
            .events
            .iter()
            .filter(|e| hit.matches(**e))
            .map(|e| e.id)
            .collect::<Vec<_>>();
        assert_eq!(matching, vec![1, 3]);
    }
}
