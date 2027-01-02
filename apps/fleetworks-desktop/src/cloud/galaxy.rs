//! The only Activity projection is the live miniature below Search.
//! Picks in the text trace never replace or filter this feed.
pub(super) mod decisions;
pub(super) mod formation;
mod space;

use super::{Cloud, Event, Pulse, Source};
use crate::{theme, State};
use rune::{Color, El, LineCap, Shape};
pub(super) use space::route;
use space::{Camera, CLUSTERS, COUNT, GROOVES, NODES, PARTICLES, ROLES};

type Point = [f32; 2];

// Reserve one spot per active source before filling the remaining budget.
// A large import cannot crowd out a quiet Vigil warning.
fn displayed(cloud: &Cloud, now: f64) -> Vec<Event> {
    let mut events = Vec::with_capacity(10);
    let mut extra = Vec::with_capacity(10);
    let mut seen = [false; Source::ALL.len()];
    for lane in &cloud.lanes {
        if let Some(pulse) = &lane.pulse {
            events.push(pulse.event);
            seen[pulse.event.source as usize] = true;
        }
    }
    for &event in cloud.events.iter().rev() {
        if now - event.at >= super::RECENT {
            break;
        }
        let lane = &cloud.lanes[event.source as usize];
        if lane.pulse.as_ref().is_some_and(|p| p.event.id == event.id)
            || lane.pending.iter().any(|p| p.id == event.id)
        {
            continue;
        }
        if !std::mem::replace(&mut seen[event.source as usize], true) {
            events.push(event);
        } else if extra.len() < 10 {
            extra.push(event);
        }
    }
    events.extend(extra.into_iter().take(10 - events.len()));
    events
}

fn path(camera: &Camera, e: Event) -> [Point; 3] {
    e.route.map(|id| camera.project(NODES[id]).0)
}

pub(super) fn route_label(e: Event) -> String {
    e.route.map(|id| formation::ARMS[id % ROLES].0).join(" → ")
}

fn distance(a: Point, b: Point) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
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

// Particle positions stay fixed. Event volume only changes the sample count.
// Primitive tint belongs to the cluster, signal tint to the travelling pulse.
fn constellation(
    mut sky: El,
    camera: &Camera,
    lights: [Option<(f32, usize)>; COUNT],
    side: f32,
) -> El {
    let mut stars = layer();
    let ice = theme::hex("#f3fdff");
    for groove in GROOVES.iter().filter(|g| lights[g.node].is_some()) {
        let tint = theme::hex(formation::ARMS[groove.node % ROLES].1);
        for grain in groove.points.iter().step_by(10) {
            let p = camera.project(grain.point).0;
            stars = dot(stars, p, 0.7, tint.alpha(0.12 + grain.light * 0.24));
        }
    }
    for (g, light) in lights.into_iter().enumerate() {
        let (center, z) = camera.project(NODES[g]);
        let (power, volume) = light.unwrap_or((0.18, 0));
        let color = theme::hex(formation::ARMS[g % ROLES].1);
        let quota = if light.is_some() { 5 + volume / 2 } else { 1 };
        for dust in CLUSTERS[g].iter().take(quota.min(PARTICLES)) {
            let (point, depth) = camera.project(dust.point);
            let alpha = (power * (0.3 + 0.66 * dust.light) * (1. + 0.37 * depth)).min(1.);
            stars = dot(stars, point, 0.68 + dust.light.powi(6), color.alpha(alpha));
        }
        if light.is_some() {
            sky = sky.child(bloom(center, 4.2 * (1. + z * 0.42), side, color, power));
            stars = dot(stars, center, 3.2, color.alpha(power * 0.75));
        }
        stars = dot(stars, center, 1.45, ice.alpha((power * 1.42).min(1.)));
    }
    sky.child(canvas(stars, side))
}

// The opening light is a visual cue only. Its endpoints come from the
// live packets, but the rays never enter route geometry or hit testing.
fn kickoff(mut sky: El, camera: &Camera, moving: &[&Pulse], now: f64, side: f32) -> El {
    let scale = 0.4;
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

fn travelling(mut sky: El, camera: &Camera, pulse: &Pulse, side: f32) -> El {
    let e = pulse.event;
    let c = e.signal.color();
    let points = path(camera, e);
    let scale = 0.54;
    let strength = scale * (1. + e.units.max(1).ilog2().min(18) as f32 * 0.025);
    let track = |w: f32, color: Color, span: &rune::Tween<[f32; 2]>| {
        canvas(layer().stroke(points, w * strength, color), side).live_trim(span)
    };
    // A single distance clock carries the tight white core across the relay.
    sky = sky.child(track(1.1, c.alpha(0.54), &pulse.trail));
    sky = sky
        .child(track(2.2, c.alpha(0.28), &pulse.tail))
        .child(track(1.5, c, &pulse.wake));
    sky.child(track(6., c.alpha(0.54), &pulse.spark))
        .child(track(3.1, theme::hex("#fcffff"), &pulse.spark))
}

fn arrival(camera: &Camera, flash: &super::Arrival, side: f32) -> El {
    let [x, y] = camera.project(NODES[flash.event.route[2]]).0;
    let scale = 0.28;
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

pub(super) fn activity(state: &State) -> El {
    let side = 40.;
    let cloud = &state.cloud;
    let camera = Camera::new(0.);
    let active = cloud.recent(state.clock);
    let animate = state.scoped_logs.window_focused && !cloud.still && !cloud.reduced.get();
    let amount = if animate {
        cloud.formation.amount
    } else if active {
        1.
    } else {
        0.
    };
    let mut sky = rune::el()
        .key("activity-miniature")
        .size(side, side)
        .motion(rune::Spring::NONE)
        .inert()
        .a11y_hidden();
    sky = formation::draw(sky, &camera, amount, side);
    if !active {
        return sky;
    }
    let mut lights = [None; COUNT];
    let mut fibres = layer();
    let mut moving = Vec::with_capacity(4);
    let events = displayed(cloud, state.clock);
    for &event in &events {
        let pulse = cloud.lanes[event.source as usize]
            .pulse
            .as_ref()
            .filter(|p| p.event.id == event.id);
        let work = event.units.max(1).ilog2().min(16) as usize;
        let weight = (1. - ((state.clock - event.at) / super::RECENT) as f32).clamp(0.08, 1.);
        let power = weight * (0.71 + work as f32 * 0.015);
        if let Some(packet) = pulse {
            moving.push(packet);
            if packet.start <= state.clock {
                lights[event.route[0]].get_or_insert((power, work));
            }
            continue;
        }
        for node in event.route {
            lights[node].get_or_insert((power, work));
        }
        if !animate {
            fibres = fibres.stroke(
                path(&camera, event),
                0.65,
                event.signal.color().alpha(0.68 * weight),
            );
        }
    }
    sky = constellation(sky.child(canvas(fibres, side)), &camera, lights, side);
    if animate {
        for flash in &cloud.arrivals {
            if events.iter().any(|e| e.id == flash.event.id) {
                sky = sky.child(arrival(&camera, flash, side));
            }
        }
        sky = kickoff(sky, &camera, &moving, state.clock, side);
        for pulse in moving {
            sky = travelling(sky, &camera, pulse, side);
        }
    }
    sky
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud::Signal;

    #[test]
    fn quiet_sources_stay_visible_during_bursts_and_history_review() {
        let mut cloud = Cloud::default();
        cloud.record(Source::Vigil, Signal::Warning, "Coverage gaps", 1, 1.);
        for i in 0..40 {
            cloud.record(Source::Studio, Signal::Transfer, "Rows", i, 2.);
        }
        cloud.advance(2., false);
        cloud.open = true;
        cloud.filter = Some(Signal::Transfer);
        cloud.selected = cloud.events.back().copied();
        let live = displayed(&cloud, 2.);
        assert_eq!(live.len(), 10);
        assert!(live.iter().any(|e| e.source == Source::Vigil));
        let expired = displayed(&cloud, 13.);
        assert!(expired.iter().all(|e| e.source != Source::Vigil));
        assert!(displayed(&cloud, 14.).is_empty());
    }

    #[test]
    fn center_kickoff_is_visual_only_and_never_replaces_the_source() {
        let mut cloud = Cloud::default();
        cloud.record(Source::Studio, Signal::Transfer, "Import", 42, 0.);
        cloud.formation.update(0., true, true);
        cloud.advance(0., true);
        let event = cloud.events[0];
        let packet = cloud.lanes[0].pulse.as_ref().unwrap();
        assert_eq!((packet.start, packet.until), (formation::KICKOFF, 1.1));
        assert_eq!(displayed(&cloud, 0.12).len(), 1);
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
