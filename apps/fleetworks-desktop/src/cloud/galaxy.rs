//! Project three world points for each electrical trace. The same two
//! straight segments drive the live view, replay, picker and rail icon.
pub(super) mod decisions;
pub(super) mod formation;
mod space;

use super::{Cloud, Event, Pick, Pulse, Signal, Source};
use crate::{theme, State};
use rune::{Color, El, LineCap, Shape};
pub(super) use space::route;
use space::{Camera, CLUSTERS, COUNT, GROOVES, NODES, PARTICLES, ROLES};
use std::f32::consts::TAU;

type Point = [f32; 2];

fn visible(cloud: &Cloud, e: Event, now: f64, small: bool) -> bool {
    if !small {
        if let Some(target) = cloud.selected {
            return e.id == target.id;
        }
        if let Some(message) = cloud.narrative.active {
            return message.includes(e);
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

fn path(camera: &Camera, e: Event) -> [Point; 3] {
    e.route.map(|id| camera.project(NODES[id]).0)
}

pub(super) fn route_label(e: Event) -> String {
    e.route.map(|id| formation::ARMS[id % ROLES].0).join(" → ")
}

fn reviewing(cloud: &Cloud, small: bool) -> bool {
    !small
        && (cloud.selected.is_some()
            || cloud.picked.is_some()
            || cloud.filter.is_some()
            || cloud.narrative.active.is_some())
}

// Replay and in-flight packets can outlive their history rows. Use exactly
// the same event set for picking and painting, even after a burst.
fn displayed(cloud: &Cloud, now: f64, small: bool) -> Vec<Event> {
    if let Some(selected) = cloud.selected.filter(|_| !small) {
        return vec![selected];
    }
    let mut events: Vec<_> = cloud
        .events
        .iter()
        .rev()
        .copied()
        .filter(|e| visible(cloud, *e, now, small))
        .take(if small { 10 } else { 32 })
        .collect();
    if !reviewing(cloud, small) {
        for packet in cloud.lanes.iter().filter_map(|lane| lane.pulse.as_ref()) {
            if !events.iter().any(|e| e.id == packet.event.id) {
                events.push(packet.event);
            }
        }
    }
    events
}

fn distance(a: Point, b: Point) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn pulse_for(cloud: &Cloud, e: Event, small: bool) -> Option<&Pulse> {
    if !small && cloud.selected.is_some() {
        return cloud.replay.as_ref().filter(|p| p.event.id == e.id);
    }
    if !small && cloud.narrative.active.is_some() {
        return None;
    }
    cloud.lanes[e.source as usize]
        .pulse
        .as_ref()
        .filter(|p| p.event.id == e.id)
}

// Finished traffic leaves lit regions, not permanent links. Explicit review
// and motion-free traces retain a static representation of the chosen route.
fn static_routes(cloud: &Cloud, small: bool) -> bool {
    cloud.still || cloud.reduced.get() || reviewing(cloud, small)
}

fn pick(cloud: &Cloud, now: f64, point: Point, side: f32) -> Option<Pick> {
    let camera = Camera::new(cloud.turn);
    let mut closest = 7. / side;
    let mut hit = None;
    let mut node_radius = 6. / side;
    let mut node = None;
    for e in displayed(cloud, now, false) {
        let pulse = pulse_for(cloud, e, false);
        if pulse.is_some_and(|p| now < p.start) {
            continue;
        }
        let mut try_node = |id: usize| {
            let dist = distance(point, camera.project(NODES[id]).0);
            if dist < node_radius {
                node = Some(Pick::Node(id));
                node_radius = dist;
            }
        };
        // A live pulse initially lights the source. Completed events retain
        // their endpoints even after the moving connection has disappeared.
        try_node(e.route[0]);
        if pulse.is_none() {
            try_node(e.route[1]);
            try_node(e.route[2]);
            if !static_routes(cloud, false) {
                continue;
            }
        }
        let path = path(&camera, e);
        // Clip both ends of the hit area to the same projected arc as live_trim.
        let (back, front) = pulse.map_or((0., f32::INFINITY), |p| {
            let length = path.windows(2).map(|w| distance(w[0], w[1])).sum::<f32>();
            let progress = p.progress(now);
            ((progress - Pulse::TRAIL) * length, progress * length)
        });
        let mut at = 0.;
        for (edge, w) in path.windows(2).enumerate() {
            let [x, y] = w[0];
            let (dx, dy) = (w[1][0] - x, w[1][1] - y);
            let len = dx.hypot(dy).max(1e-7);
            let from = ((back - at) / len).max(0.);
            let to = ((front - at) / len).min(1.);
            at += len;
            if from > to {
                continue;
            }
            let t = (((point[0] - x) * dx + (point[1] - y) * dy) / (len * len)).clamp(from, to);
            let dist = distance(point, [x + dx * t, y + dy * t]);
            if dist < closest {
                hit = Some(Pick::Edge(e.route[edge], e.route[edge + 1]));
                closest = dist;
            }
            if to >= 1. {
                try_node(e.route[edge + 1]);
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

#[derive(Clone, Copy)]
struct Light {
    color: Color,
    power: f32,
    volume: usize,
    ring: bool,
}

// The small avatar samples the same clusters, without paying for the full
// particle field or the selection rings.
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
    if !small {
        // The short hop follows the dense axis. Only a live packet, a
        // review or Still mode adds a lit line or a selectable edge.
        for groove in GROOVES.iter() {
            let selected = lights[groove.node].filter(|light| light.ring);
            let tint = selected.map_or_else(
                || theme::hex(formation::ARMS[groove.node % ROLES].1),
                |light| light.color,
            );
            let gain = if selected.is_some() {
                1.5
            } else if reviewing {
                0.6
            } else {
                1.
            };
            for grain in &groove.points {
                let (point, depth) = camera.project(grain.point);
                let alpha = (0.16 + 0.38 * grain.light) * (1. + depth * 0.4);
                mist = dot(
                    mist,
                    point,
                    scale * (0.55 + grain.light * 0.68),
                    tint.alpha((alpha * gain).min(1.)),
                );
            }
        }
    }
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
            scale * (35. + volume as f32 * 0.72)
        };
        if !small || lit {
            sky = sky.child(bloom(center, radius * depth, side, color, power * 0.76));
        }
        let quota = if small {
            if lit {
                6
            } else {
                1
            }
        } else if lit {
            (38 + volume * 2).min(PARTICLES)
        } else {
            14
        };
        for dust in CLUSTERS[g].iter().take(quota) {
            let (point, z) = camera.project(dust.point);
            let alpha = (power * (0.29 + 0.66 * dust.light) * (1. + 0.37 * z)).min(1.);
            let c = if dust.light > 0.87 { ice } else { color };
            if lit && !small && dust.light > 0.88 {
                mist = dot(mist, point, 5. * scale, color.alpha(alpha * 0.09));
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

// The opening light is a visual cue only. Its endpoints come from the
// live packets, but the rays never enter route geometry or hit testing.
fn kickoff(
    mut sky: El,
    camera: &Camera,
    moving: &[&Pulse],
    now: f64,
    side: f32,
    small: bool,
) -> El {
    let scale = if small {
        0.4
    } else {
        (side / 300.).clamp(0.7, 1.65)
    };
    let white = theme::hex("#f5fbff");
    let mut rays = layer();
    let mut power = 0_f32;
    for pulse in moving.iter().filter(|p| p.start > now) {
        let remaining = ((pulse.start - now) / formation::KICKOFF) as f32;
        power = power.max(remaining);
        let target = camera.project(NODES[pulse.event.route[0]]).0;
        let along = |t: f32| target.map(|v| 0.5 + (v - 0.5) * t);
        let tip = along(1. - remaining);
        let tail = along((0.48 - remaining).max(0.));
        let tint = pulse.event.signal.color();
        rays = rays
            .line(
                [0.5; 2],
                tip,
                scale * 5.,
                LineCap::Round,
                tint.alpha(0.14 * remaining),
            )
            .line(tail, tip, scale * 1.35, LineCap::Round, tint.alpha(0.85));
        rays = dot(rays, tip, 3. * scale, white);
        sky = sky.child(bloom(tip, 10. * scale, side, tint, 0.84));
    }
    if power > 0. {
        sky =
            sky.child(canvas(rays, side))
                .child(bloom([0.5; 2], side * 0.105, side, white, power));
    }
    sky
}

fn travelling(mut sky: El, camera: &Camera, pulse: &Pulse, side: f32, small: bool) -> El {
    let e = pulse.event;
    let c = e.signal.color();
    let points = path(camera, e);
    let scale = if small {
        0.54
    } else {
        (side / 260.).clamp(0.76, 1.65)
    };
    let strength = scale * (1. + e.units.max(1).ilog2().min(18) as f32 * 0.025);
    let track = |w: f32, color: Color, span: &rune::Tween<[f32; 2]>| {
        canvas(layer().stroke(points, w * strength, color), side).live_trim(span)
    };
    // A single distance clock carries the tight white core across the relay.
    sky = sky.child(track(1.1, c.alpha(0.54), &pulse.trail));
    if !small {
        sky = sky
            .child(track(4.8, c.alpha(0.12), &pulse.tail))
            .child(track(1.5, c.alpha(0.82), &pulse.tail))
            .child(track(2.0, c, &pulse.wake))
            .child(track(12., c.alpha(0.12), &pulse.spark));
    }
    sky.child(track(6., c.alpha(0.54), &pulse.spark))
        .child(track(3.1, theme::hex("#fcffff"), &pulse.spark))
}

fn arrival(camera: &Camera, flash: &super::Arrival, side: f32, small: bool) -> El {
    let [x, y] = camera.project(NODES[flash.event.route[2]]).0;
    let scale = if small {
        0.28
    } else {
        (side / 310.).clamp(0.7, 1.65)
    };
    let reach = 12. * scale / side;
    let color = flash.event.signal.color();
    let white = theme::hex("#fcffff");
    let mut rays = dot(layer(), [x, y], 10. * scale, color.alpha(0.4));
    for [dx, dy] in [
        [reach, 0.],
        [0., reach],
        [reach * 0.4, reach * 0.4],
        [reach * 0.4, -reach * 0.4],
    ] {
        rays = rays.line(
            [x - dx, y - dy],
            [x + dx, y + dy],
            1.2 * scale,
            LineCap::Round,
            white,
        );
    }
    canvas(dot(rays, [x, y], 5. * scale, white), side).live_opacity(&flash.opacity)
}

pub(super) fn sphere(state: &State, side: f32, small: bool, compact: bool) -> El {
    let cloud = &state.cloud;
    let camera = Camera::new(if small { 0. } else { cloud.turn });
    let review = reviewing(cloud, small);
    let idle = !review && !cloud.recent(state.clock);
    let animate = state.scoped_logs.window_focused && !cloud.still && !cloud.reduced.get();
    let amount = if review {
        1.
    } else if !animate {
        if idle {
            0.
        } else {
            1.
        }
    } else {
        cloud.formation.amount
    };
    // The gesture area is transparent. Geometry already interpolates in 3D
    // and the wake uses its own clock, so avoid a second layout spring when
    // layers enter or leave the scene.
    let mut sky = rune::el().size(side, side).motion(rune::Spring::NONE);
    sky = formation::draw(sky, &camera, amount, side, small, animate && idle);
    if !idle {
        let mut lights = [None; COUNT];
        let mut linked = [[false; COUNT]; COUNT];
        let show_routes = static_routes(cloud, small);
        let mut fibres = layer();
        let mut moving = Vec::with_capacity(4);
        let events = displayed(cloud, state.clock, small);
        let focus = !small
            && (cloud.selected.is_some()
                || cloud.picked.is_some()
                || cloud.narrative.active.is_some());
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
            if let Some(priming) = pulse.filter(|p| state.clock < p.start) {
                moving.push(priming);
                continue;
            }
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
            if !show_routes {
                continue;
            }
            for edge in e.route.windows(2) {
                let (a, b) = (edge[0].min(edge[1]), edge[0].max(edge[1]));
                if linked[a][b] {
                    continue;
                }
                linked[a][b] = true;
                let segment = [a, b].map(|id| camera.project(NODES[id]).0);
                let strength = if review { 0.94 } else { 0.68 * weight };
                let width = if small {
                    0.65
                } else if focus {
                    (side / 160.).clamp(1.5, 3.2)
                } else {
                    0.94
                };
                if !small {
                    fibres = fibres.stroke(segment, width * 3.4, color.alpha(0.09 * strength));
                }
                fibres = fibres.stroke(segment, width, color.alpha(strength));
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
        if animate && (small || cloud.narrative.active.is_none()) {
            for flash in &cloud.arrivals {
                if flash.replay == (!small && cloud.selected.is_some())
                    && events.iter().any(|e| e.id == flash.event.id)
                {
                    sky = sky.child(arrival(&camera, flash, side, small));
                }
            }
        }
        if animate && !review {
            sky = kickoff(sky, &camera, &moving, state.clock, side, small);
        }
        for pulse in moving {
            sky = travelling(sky, &camera, pulse, side, small);
        }
    }
    if small {
        return sky.inert().a11y_hidden();
    }
    sky.key("cloud-projection")
        .role("img")
        .label(if idle { "Neural cloud · Idle · Five arms for Perception, Memory, Association, Prediction and Attention. Drag to rotate." } else { "Neural cloud · Drag to rotate or select a highlighted connection" })
        .on_drag(move |state: &mut State, drag, tx| {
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
                    if hit.is_some() {
                        cloud.reveal_link(tx);
                        if compact { cloud.processes = false; }
                    }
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

    fn middle(a: Point, b: Point) -> Point {
        std::array::from_fn(|i| (a[i] + b[i]) * 0.5)
    }

    #[test]
    fn live_and_replayed_hops_only_expose_the_visible_wake() {
        let mut cloud = Cloud::default();
        cloud.record(Source::Studio, Signal::Critical, "Join failed", 300, 0.);
        cloud.advance(0., true);
        let event = cloud.events[0];
        let [a, b, c] = event.route;
        for replay in [false, true] {
            if replay {
                cloud.selected = Some(event);
                cloud.open = true;
                cloud.replay = Some(Pulse::new(event, 21., 1350));
                // The selected copy must still draw and pick after history eviction.
                cloud.events.clear();
            }
            let pulse = pulse_for(&cloud, event, false).unwrap();
            let [x, y, z] = path(&Camera::new(0.), event);
            let relay = distance(x, y) / (distance(x, y) + distance(y, z));
            let when =
                |fraction: f32| pulse.start + f64::from(fraction) * (pulse.until - pulse.start);
            let first = when(relay * 0.5 + 0.03);
            let second = when((1. + relay) * 0.5 + 0.03);
            assert_eq!(pick(&cloud, pulse.start, middle(x, y), 540.), None);
            assert_eq!(
                pick(&cloud, first, middle(x, y), 540.),
                Some(Pick::Edge(a, b))
            );
            assert_eq!(pick(&cloud, first, middle(y, z), 540.), None);
            assert_eq!(pick(&cloud, first, z, 540.), None);
            assert_eq!(pick(&cloud, second, middle(x, y), 540.), None);
            assert_eq!(
                pick(&cloud, second, middle(y, z), 540.),
                Some(Pick::Edge(b, c))
            );
        }
    }

    #[test]
    fn center_kickoff_is_visual_only_and_never_replaces_the_source() {
        let mut cloud = Cloud::default();
        cloud.record(Source::Studio, Signal::Transfer, "Import", 42, 0.);
        cloud.formation.update(0., true, true);
        cloud.advance(0., true);
        let event = cloud.events[0];
        let packet = pulse_for(&cloud, event, false).unwrap();
        assert_eq!((packet.start, packet.until), (formation::KICKOFF, 1.1));
        let origin = path(&Camera::new(0.), event)[0];
        assert_eq!(packet.progress(0.12), 0.);
        assert_eq!(pick(&cloud, 0.12, middle([0.5; 2], origin), 540.), None);
        assert_eq!(pick(&cloud, 0.12, origin, 540.), None);
        assert_eq!(
            pick(&cloud, 0.28, origin, 540.),
            Some(Pick::Node(event.route[0]))
        );
        cloud.record(Source::Vigil, Signal::Warning, "Coverage gaps", 1, 0.1);
        cloud.formation.update(0.1, true, true);
        cloud.advance(0.1, true);
        assert_eq!(
            cloud.lanes[1].pulse.as_ref().unwrap().start,
            formation::KICKOFF
        );
        cloud.record(Source::Bbk, Signal::Process, "Planning move", 1, 0.42);
        cloud.formation.update(0.42, true, true);
        cloud.advance(0.42, true);
        assert_eq!(cloud.lanes[2].pulse.as_ref().unwrap().start, 0.42);
        assert_eq!(cloud.events.len(), 3);
        assert_eq!(cloud.events[0].route, event.route);
    }

    #[test]
    fn cloud_and_trace_list_select_each_other_after_rotation() {
        use rune::{Env, Runtime};
        let mut state = crate::tests::registered_fixture();
        state.fixture_venture("cloud-detail");
        state.cloud.turn = 0.36;
        let mut rt = Runtime::new(state, crate::app::view, (1366., 820.), Env::new(true, 1.));
        rt.poll = crate::app::spec().poll;
        rt.set_system_reduced_motion(true);
        rt.frame(0.);
        rt.frame(0.02);
        let (x, y) = rt.find("cloud-event-12").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        let event = rt.state.cloud.selected.unwrap();
        assert_eq!(event.id, 12);
        let [a, b, _] = path(&Camera::new(rt.state.cloud.turn), event);
        let [u, v] = middle(a, b);
        let ([left, top, w, h], _) = rt.presented("cloud-projection").unwrap();
        rt.pointer_down(left + u * w, top + v * h);
        rt.pointer_up(left + u * w, top + v * h);
        rt.frame(0.02);
        assert_eq!(
            rt.state.cloud.picked,
            Some(Pick::Edge(event.route[0], event.route[1]))
        );
        assert!(rt.state.cloud.selected.is_none());
        assert!(rt.find("cloud-event-12").is_some());
        assert!(rt.find("cloud-event-11").is_none());
    }

    #[test]
    fn spent_wakes_leave_nodes_but_only_review_and_motion_free_modes_keep_edges() {
        let mut cloud = Cloud::default();
        cloud.record(Source::Studio, Signal::Critical, "Join failed", 300, 0.);
        cloud.advance(0., true);
        cloud.advance(1.2, true);
        let event = cloud.events[0];
        let [a, b, _] = event.route;
        let camera = Camera::new(0.);
        let arc = middle(camera.project(NODES[a]).0, camera.project(NODES[b]).0);
        assert!(pick(&cloud, 1.2, arc, 540.).is_none());
        assert_eq!(
            pick(&cloud, 1.2, camera.project(NODES[b]).0, 540.),
            Some(Pick::Node(b))
        );
        cloud.selected = Some(event);
        assert_eq!(pick(&cloud, 21., arc, 540.), Some(Pick::Edge(a, b)));
        cloud.reset_selection();
        cloud.still = true;
        assert_eq!(pick(&cloud, 1.2, arc, 540.), Some(Pick::Edge(a, b)));
        cloud.still = false;
        cloud.reduced.set(true);
        assert_eq!(pick(&cloud, 1.2, arc, 540.), Some(Pick::Edge(a, b)));
        assert!(pick(&cloud, 21., arc, 540.).is_none());
    }

    #[test]
    fn all_signal_paths_have_two_finite_bounded_spans_after_rotation() {
        for source in Source::ALL {
            for signal in Signal::ALL {
                for label in ["Import", "Profile", "Refresh"] {
                    let ids = route(source, signal);
                    let event = Event {
                        id: 1,
                        source,
                        signal,
                        label,
                        units: 1,
                        at: 0.,
                        route: ids,
                    };
                    for turn in [0., 0.7, 2.8] {
                        let camera = Camera::new(turn);
                        let points = path(&camera, event);
                        assert_eq!(points, ids.map(|id| camera.project(NODES[id]).0));
                        assert!(points.windows(2).all(|w| w[0] != w[1]));
                        assert!(points.iter().all(|&p| distance([0.5; 2], p) < 0.47));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod message_tests {
    use super::*;

    #[test]
    fn review_includes_both_legs_of_every_contributor_while_rail_stays_live() {
        let mut c = Cloud::default();
        c.fixture("cloud-detail");
        c.advance(9., true);
        c.narrative.active = Some(c.narrative.messages[2]);
        c.turn = 0.36;
        let camera = Camera::new(c.turn);
        let events = displayed(&c, 9.2, false);
        assert_eq!(
            events.iter().map(|e| e.id).collect::<Vec<_>>(),
            [9, 6, 3, 1]
        );
        for e in events {
            assert!(pulse_for(&c, e, false).is_none());
            for p in path(&camera, e).windows(2) {
                let center = std::array::from_fn(|i| (p[0][i] + p[1][i]) * 0.5);
                let hit = pick(&c, 9.2, center, 600.).expect("selectable route");
                assert!(hit.matches(e));
            }
        }
        assert!(displayed(&c, 9.2, true).iter().any(|e| e.id == 12));
        c.advance(22., true);
        assert_eq!(displayed(&c, 22., false).len(), 4);
        assert!(displayed(&c, 22., true).is_empty());
    }
}
