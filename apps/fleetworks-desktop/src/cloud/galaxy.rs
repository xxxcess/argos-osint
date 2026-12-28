//! Native adaptation of the Venture demo's Synaptic dome. The same sampled
//! fibres drive illumination, selection, hit testing and the small avatar.
mod space;

use super::{Cloud, Event, Pick, Pulse, Signal, Source};
use crate::{theme, State};
use rune::{Color, El, LineCap, Shape};
pub(super) use space::route;
use space::{noise, project_edge, Camera, CLUSTERS, COUNT, NODES, PARTICLES, SAMPLES};
use std::f32::consts::TAU;

type Point = [f32; 2];

fn visible(cloud: &Cloud, e: Event, now: f64, small: bool) -> bool {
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
        && !cloud.lanes[e.source as usize]
            .pending
            .iter()
            .any(|p| p.id == e.id)
}

fn fibre(camera: &Camera, e: Event) -> Vec<Point> {
    let [a, b, c] = e.route;
    let mut path = Vec::with_capacity(2 * SAMPLES + 1);
    path.extend(project_edge(camera, a, b));
    path.extend_from_slice(&project_edge(camera, b, c)[1..]);
    path
}

fn distance(a: Point, b: Point) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn pulse_for(cloud: &Cloud, e: Event, small: bool) -> Option<&Pulse> {
    if !small && cloud.selected.is_some() {
        return cloud.replay.as_ref().filter(|p| p.event.id == e.id);
    }
    cloud.lanes[e.source as usize]
        .pulse
        .as_ref()
        .filter(|p| p.event.id == e.id)
}

fn pick(cloud: &Cloud, now: f64, point: Point, side: f32) -> Option<Pick> {
    let camera = Camera::new(cloud.turn);
    let mut closest = 7. / side;
    let mut hit = None;
    let mut node_radius = 6. / side;
    let mut node = None;
    for e in cloud
        .events
        .iter()
        .rev()
        .copied()
        .filter(|e| visible(cloud, *e, now, false))
        .take(32)
    {
        let path = fibre(&camera, e);
        // Rune trims by projected arc length. Do not expose unvisited spans.
        let mut remaining = pulse_for(cloud, e, false).map_or(f32::INFINITY, |p| {
            p.progress(now) * path.windows(2).map(|w| distance(w[0], w[1])).sum::<f32>()
        });
        for (i, w) in path.windows(2).enumerate() {
            let [x, y] = w[0];
            let (dx, dy) = (w[1][0] - x, w[1][1] - y);
            let len = dx.hypot(dy).max(1e-7);
            let edge = i / SAMPLES;
            let t = (((point[0] - x) * dx + (point[1] - y) * dy) / (len * len))
                .clamp(0., (remaining / len).min(1.));
            let dist = distance(point, [x + dx * t, y + dy * t]);
            if dist < closest {
                hit = Some(Pick::Edge(e.route[edge], e.route[edge + 1]));
                closest = dist;
            }
            for (k, p) in [(i, w[0]), (i + 1, w[1])] {
                if k % SAMPLES == 0
                    && (k == i || remaining >= len)
                    && distance(point, p) < node_radius
                {
                    node = Some(Pick::Node(e.route[k / SAMPLES]));
                    node_radius = distance(point, p);
                }
            }
            remaining -= len;
            if remaining <= 0. {
                break;
            }
        }
    }
    node.or(hit)
}

fn layer() -> Shape {
    Shape::new().view_box(1., 1.)
}
fn dot(shape: Shape, [x, y]: Point, width: f32, color: Color) -> Shape {
    shape.line([x, y], [x + 0.0001, y], width, LineCap::Round, color)
}
fn canvas(shape: Shape, side: f32) -> El {
    rune::canvas(shape)
        .absolute(0., 0.)
        .size(side, side)
        .inert()
        .a11y_hidden()
}

fn bloom([x, y]: Point, r: f32, side: f32, c: Color, power: f32) -> El {
    rune::el()
        .absolute(x * side - r, y * side - r)
        .size(2. * r, 2. * r)
        .radial_gradient(
            [0.5, 0.5],
            r,
            [
                (0., c.alpha(power)),
                (0.09, c.alpha(0.82 * power)),
                (0.2, c.alpha(0.52 * power)),
                (0.4, c.alpha(0.22 * power)),
                (0.7, c.alpha(0.06 * power)),
                (1., c.alpha(0.)),
            ],
        )
        .inert()
        .a11y_hidden()
}

fn dust(camera: &Camera, small: bool, idle: bool, reviewing: bool) -> Shape {
    let ice = theme::hex("#b8ddff");
    let mut sky = layer();
    let count = match (small, idle) {
        (true, true) => 74,
        (true, false) => 22,
        (false, true) => 430,
        _ => 310,
    };
    for i in 0..count {
        let t = (i as f32 + 0.5) / count as f32;
        let light = noise(11 * i + 4);
        let p = if idle {
            let r = t.powf(1.52) * 0.465;
            let a = t * 7.6 + (i % 3) as f32 * TAU / 3. + (noise(i) - 0.5) * 0.74;
            let (u, v) = (
                a.cos() * r,
                a.sin() * r * 0.67 + (noise(i + 3) - 0.5) * 0.024,
            );
            [0.5 + u * 0.88 + v * 0.46, 0.5 + v * 0.88 - u * 0.46]
        } else {
            let z = noise(i * 3 + 2) * 2. - 1.;
            let a = i as f32 * 2.399;
            let r = 0.92 * t.cbrt();
            let d = (1. - z * z).sqrt() * r;
            camera.project([d * a.cos(), d * a.sin(), z * r]).0
        };
        let alpha = if idle {
            0.87 - t * 0.48
        } else if reviewing {
            0.10
        } else {
            0.26
        };
        let c = if light > 0.75 {
            ice
        } else {
            theme::hex("#7ba4ed")
        };
        sky = dot(
            sky,
            p,
            0.66 + light.powi(6) * 1.1,
            c.alpha(alpha * (0.35 + 0.65 * light)),
        );
    }
    sky
}

#[derive(Clone, Copy)]
struct Light {
    color: Color,
    power: f32,
    volume: usize,
    ring: bool,
}

// The small avatar samples the same clusters, without paying for the full
// particle field, branch filaments or the selection rings.
fn constellation(
    mut sky: El,
    camera: &Camera,
    lights: [Option<Light>; COUNT],
    side: f32,
    small: bool,
    reviewing: bool,
) -> El {
    let mut mist = layer();
    let mut stars = layer();
    let scale = (side / 255.).clamp(0.62, 1.8);
    let cool = theme::hex("#95c4ff");
    let ice = theme::hex("#f3fdff");
    for (g, light) in lights.into_iter().enumerate() {
        let (center, z) = camera.project(NODES[g]);
        let depth = 1. + z * 0.42;
        let lit = light.is_some();
        let Light {
            color,
            power,
            volume,
            ring,
        } = light.unwrap_or(Light {
            color: cool,
            power: if reviewing { 0.13 } else { 0.27 },
            volume: 0,
            ring: false,
        });
        let radius = if small {
            4.2
        } else {
            scale * (27. + volume as f32 * 0.64)
        };
        if !small || lit {
            sky = sky.child(bloom(center, radius * depth, side, color, power * 0.98));
        }
        let quota = if small {
            if lit {
                6
            } else {
                1
            }
        } else if lit {
            (55 + volume * 2).min(PARTICLES)
        } else {
            26
        };
        let local = &CLUSTERS[g];
        let mut points = [center; PARTICLES];
        for (i, dust) in local.iter().enumerate().take(quota).skip(1) {
            let (point, z) = camera.project(dust.point);
            points[i] = point;
            let alpha = (power * (0.27 + 0.6 * dust.light) * (1. + 0.37 * z)).min(1.);
            let c = if dust.light > 0.87 { ice } else { color };
            if lit && !small {
                mist = mist.line(
                    points[dust.parent],
                    point,
                    (scale * 0.64).min(0.95),
                    LineCap::Round,
                    color.alpha(alpha * 0.20),
                );
                // Short sprays of fainter points give the glow a granular edge.
                if i % 2 == 0 {
                    for n in 0..3 {
                        let seed = (g * PARTICLES + i) * 9 + n;
                        let q = [
                            point[0] + (noise(seed) - 0.5) * 0.032,
                            point[1] + (noise(seed + 3) - 0.5) * 0.028,
                        ];
                        mist = dot(mist, q, 0.71 * scale, c.alpha(alpha * 0.66));
                    }
                }
                if dust.light > 0.91 {
                    mist = dot(mist, point, 5. * scale, color.alpha(alpha * 0.12));
                }
            }
            stars = dot(
                stars,
                point,
                scale * (0.72 + dust.light.powi(6) * 1.34),
                c.alpha(alpha),
            );
        }
        let size = if small {
            1.48
        } else {
            scale * depth * (1.8 + power * 1.7)
        };
        if lit {
            stars = dot(stars, center, size * 2.9, color.alpha(power * 0.16));
            stars = dot(stars, center, size * 1.7, color.alpha(power * 0.56));
            if !small {
                for [dx, dy] in [[size * 2.8 / side, 0.], [0., size * 1.75 / side]] {
                    let [x, y] = center;
                    stars = stars.line(
                        [x - dx, y - dy],
                        [x + dx, y + dy],
                        0.86,
                        LineCap::Round,
                        color.alpha(power * 0.61),
                    );
                }
            }
        }
        if ring {
            let r = 0.021;
            let points: Vec<_> = (0..32)
                .map(|n| {
                    let a = TAU * n as f32 / 32.;
                    [center[0] + r * a.cos(), center[1] + r * a.sin()]
                })
                .collect();
            stars = stars.stroke_with(points, true, 1.3 * scale, LineCap::Round, color.alpha(0.94));
        }
        stars = dot(stars, center, size, ice.alpha((power * 1.42).min(1.)));
    }
    sky.child(canvas(mist, side)).child(canvas(stars, side))
}

fn travelling(mut sky: El, camera: &Camera, pulse: &Pulse, side: f32, small: bool) -> El {
    let e = pulse.event;
    let c = e.signal.color();
    let path = fibre(camera, e);
    let scale = if small {
        0.54
    } else {
        (side / 260.).clamp(0.76, 1.65)
    };
    let volume = e.units.max(1).ilog2().min(18) as f32;
    let strength = scale * (1. + volume * 0.025);
    let track = |points: &[Point], w: f32, color: Color, span: &rune::Tween<[f32; 2]>| {
        canvas(layer().stroke(points, w * strength, color), side).live_trim(span)
    };
    // The tip lights each nucleus only on arrival. A narrow white core,
    // two shorter wakes and a fading tail share Rune's render clock.
    let mut drawn = layer();
    for piece in path.windows(SAMPLES + 1).step_by(SAMPLES) {
        drawn = dot(drawn, piece[0], 3.5 * strength, c);
        drawn = drawn.stroke(piece, 1.25 * strength, c.alpha(0.68));
    }
    sky = sky.child(canvas(drawn, side).live_trim(&pulse.trail));
    if !small {
        sky = sky
            .child(track(&path, 5., c.alpha(0.1), &pulse.tail))
            .child(track(&path, 2., c.alpha(0.43), &pulse.tail))
            .child(track(&path, 2.8, c.alpha(0.86), &pulse.wake));
        if matches!(
            e.signal,
            Signal::Transfer | Signal::Aggregate | Signal::Critical
        ) {
            for sign in [-1., 1.] {
                let mut branch = path.clone();
                for i in 1..path.len() - 1 {
                    let [dx, dy] = [
                        path[i + 1][0] - path[i - 1][0],
                        path[i + 1][1] - path[i - 1][1],
                    ];
                    let offset = sign * 0.011 * (i as f32 * TAU / (SAMPLES * 2) as f32).sin().abs()
                        / dx.hypot(dy).max(0.0001);
                    branch[i] = [path[i][0] - dy * offset, path[i][1] + dx * offset];
                }
                sky = sky
                    .child(track(&branch, 0.86, c.alpha(0.52), &pulse.tail))
                    .child(track(&branch, 1.75, c.alpha(0.88), &pulse.follower));
            }
        }
    }
    if !small {
        sky = sky
            .child(track(&path, 29., c.alpha(0.035), &pulse.spark))
            .child(track(&path, 17., c.alpha(0.10), &pulse.spark))
            .child(track(&path, 9., c.alpha(0.30), &pulse.spark));
    }
    for (w, alpha) in [(22., 0.055), (13., 0.17), (6., 0.74)] {
        sky = sky.child(track(&path, w, c.alpha(alpha), &pulse.spark));
    }
    sky.child(track(&path, 3.3, theme::hex("#fcffff"), &pulse.spark))
}

pub(super) fn sphere(state: &State, side: f32, small: bool) -> El {
    let cloud = &state.cloud;
    let camera = Camera::new(if small { 0. } else { cloud.turn });
    let review =
        !small && (cloud.selected.is_some() || cloud.picked.is_some() || cloud.filter.is_some());
    let idle = !review
        && cloud
            .events
            .back()
            .is_none_or(|e| state.clock - e.at >= super::RECENT);
    let mut sky = rune::el()
        .size(side, side)
        .radius(side / 2.)
        .radial_gradient(
            [0.5, 0.5],
            side * 0.5,
            [
                (0., theme::hex("#0b1528")),
                (0.65, theme::hex("#0f1c32")),
                (0.84, theme::hex("#13223b")),
                (0.905, theme::hex("#182c4b")),
                (0.93, theme::hex("#20385a")),
                (0.946, theme::hex("#1b304f")),
                (0.98, theme::hex("#15243b").alpha(0.65)),
                (1., Color::TRANSPARENT),
            ],
        )
        .child(canvas(dust(&camera, small, idle, review), side));
    if idle {
        sky = sky
            .child(bloom(
                [0.5; 2],
                side * 0.24,
                side,
                theme::hex("#599fff"),
                0.74,
            ))
            .child(bloom(
                [0.5; 2],
                side * 0.085,
                side,
                theme::hex("#d5f2ff"),
                0.98,
            ));
    } else {
        let mut lights = [None; COUNT];
        let mut heat = [[0u8; COUNT]; COUNT];
        let mut fibres = layer();
        let mut moving = Vec::with_capacity(4);
        let mut events: Vec<_> = cloud
            .events
            .iter()
            .rev()
            .copied()
            .filter(|e| visible(cloud, *e, state.clock, small))
            .take(if small { 10 } else { 32 })
            .collect();
        if let Some(selected) = cloud.selected.filter(|_| !small) {
            events = vec![selected];
        } else if !review {
            // A burst may push a moving event beyond the history window.
            // Finish the visible packet before advancing to its successor.
            for lane in &cloud.lanes {
                if let Some(p) = &lane.pulse {
                    if !events.iter().any(|e| e.id == p.event.id) {
                        events.push(p.event);
                    }
                }
            }
        }
        let focus = !small && (cloud.selected.is_some() || cloud.picked.is_some());
        let brightness = |at: f64| {
            if review {
                1.
            } else {
                (1. - ((state.clock - at) / super::RECENT) as f32).clamp(0.08, 1.)
            }
        };
        for e in &events {
            let color = e.signal.color();
            let weight = brightness(e.at);
            let pulse = pulse_for(cloud, *e, small);
            let work = e.units.max(1).ilog2().min(16) as usize;
            for &id in &e.route {
                if pulse.is_some() && id != e.route[0] {
                    continue;
                }
                lights[id].get_or_insert(Light {
                    color,
                    power: if focus {
                        1.
                    } else {
                        weight * (0.71 + work as f32 * 0.015)
                    },
                    volume: work,
                    ring: focus,
                });
            }
            if let Some(pulse) = pulse {
                moving.push(pulse);
                continue;
            }
            for edge in e.route.windows(2) {
                let (a, b) = (edge[0].min(edge[1]), edge[0].max(edge[1]));
                heat[a][b] += 1;
            }
        }
        for e in events {
            let weight = brightness(e.at);
            if pulse_for(cloud, e, small).is_some() {
                continue;
            }
            for edge in e.route.windows(2) {
                let (a, b) = (edge[0].min(edge[1]), edge[0].max(edge[1]));
                let hits = std::mem::take(&mut heat[a][b]);
                if hits == 0 {
                    continue;
                }
                let curve = project_edge(&camera, a, b);
                let color = e.signal.color();
                let strength = if review {
                    0.94
                } else {
                    (0.11 + (hits.min(5) as f32) * 0.041) * weight
                };
                let width = if small {
                    0.65
                } else if focus {
                    (side / 160.).clamp(1.5, 3.2)
                } else {
                    0.94
                };
                if !small {
                    fibres = fibres.stroke(curve, width * 3.4, color.alpha(0.09 * strength));
                    for (i, &[x, y]) in curve.iter().enumerate().skip(1) {
                        let jitter =
                            0.018 * (i as f32 * std::f32::consts::PI / SAMPLES as f32).sin();
                        let seed = (a * COUNT + b) * SAMPLES + i;
                        let p = [
                            x + jitter * (noise(seed) - 0.5),
                            y + jitter * (noise(seed + 1) - 0.5),
                        ];
                        fibres = dot(
                            fibres,
                            p,
                            1.14,
                            color.alpha((0.14 + noise(seed + 2)) * strength),
                        );
                    }
                }
                fibres = fibres.stroke(curve, width, color.alpha(strength));
            }
        }
        sky = constellation(
            sky.child(canvas(fibres, side)),
            &camera,
            lights,
            side,
            small,
            review,
        );
        for pulse in moving {
            sky = travelling(sky, &camera, pulse, side, small);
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
        let point = Camera::new(cloud.turn).project(NODES[first]).0;
        let hit = pick(&cloud, 0., point, 240.).unwrap();
        let matching = cloud
            .events
            .iter()
            .filter(|e| hit.matches(**e))
            .map(|e| e.id)
            .collect::<Vec<_>>();
        assert_eq!(matching, vec![1, 3]);
    }

    #[test]
    fn curved_fibres_reverse_exactly_and_pick_only_visited_segments() {
        let mut cloud = Cloud::default();
        cloud.record(Source::Studio, Signal::Critical, "Join failed", 300, 0.);
        cloud.advance(0., true);
        let camera = Camera::new(0.);
        let [a, b, c] = cloud.events[0].route;
        let curve = project_edge(&camera, a, b);
        let mut reversed = project_edge(&camera, b, a);
        reversed.reverse();
        assert_eq!(curve, reversed);
        assert_eq!(curve[0], camera.project(NODES[a]).0);
        assert_eq!(curve[SAMPLES], camera.project(NODES[b]).0);
        let chord = std::array::from_fn(|i| (curve[0][i] + curve[SAMPLES][i]) * 0.5);
        let arc = curve[SAMPLES / 2];
        assert!(distance(chord, arc) > 0.015);
        assert!(pick(&cloud, 0.01, arc, 540.).is_none());
        assert!(matches!(pick(&cloud,1.09,arc,540.),Some(Pick::Edge(x,y)) if x==a && y==b));
        assert!(pick(&cloud, 0.01, camera.project(NODES[c]).0, 540.).is_none());
    }

    #[test]
    fn all_signal_paths_have_two_finite_bounded_spans_after_rotation() {
        for source in Source::ALL {
            for signal in Signal::ALL {
                for label in ["Import", "Profile", "Refresh"] {
                    let ids = route(source, signal, label);
                    for pair in ids.windows(2) {
                        assert_ne!(pair[0], pair[1]);
                        for turn in [0., 0.7, 2.8] {
                            let points = project_edge(&Camera::new(turn), pair[0], pair[1]);
                            assert!(points.iter().all(|&p| distance([0.5; 2], p) < 0.47));
                        }
                    }
                }
            }
        }
    }
}
