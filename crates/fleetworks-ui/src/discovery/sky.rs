//! Dust is decorative. Groups and matching observations share the same
//! projection for both painting and picking, including the visible links.

use super::model::Destination;
use super::{Access, Session, TrailStop};
use crate::theme::hex;
use rune::{Color, El, Key, LineCap, Mods, Shape};
use rune_kit::Kit;
use std::f32::consts::TAU;
use std::rc::Rc;
use std::sync::LazyLock;

type World = [f32; 3];
type Point = [f32; 2];

pub(super) const FOCUS: &str = "#FFBF60";
pub(super) const GROUP: &str = "#ACA2FF";
pub(super) const MATCH: &str = "#56DCD9";
pub(super) const TRAIL: &str = "#90A6BF";

pub(super) struct Scene {
    pub nodes: Vec<(String, String)>,
    pub links: Vec<(String, String)>,
    pub active: usize,
    pub seed: String,
    pub history: Vec<TrailStop>,
    pub follow: Option<Destination>,
}

// The seed remains at the center. Give matches their own arc so a link
// never passes through the selectable core of an unrelated group.
const GROUPS: [World; 5] = [
    [-0.78, 0.0, 0.16],
    [0.0, -0.78, -0.06],
    [0.0, 0.78, 0.01],
    [-0.55, -0.55, 0.15],
    [-0.55, 0.55, -0.14],
];
const HISTORY: [World; 3] = [[0.55, -0.55, -0.19], [0.78, 0.0, 0.10], [0.55, 0.55, 0.08]];

struct Camera {
    side: f32,
    radius: f32,
    inset: f32,
    sin: f32,
    cos: f32,
}

impl Camera {
    fn new(side: f32, turn: f32, zoom: f32) -> Self {
        let (sin, cos) = turn.sin_cos();
        Self {
            side,
            // Keep all cores in the viewport even at maximum zoom.
            radius: side * (0.46 + (zoom - 1.0) * 0.12),
            inset: 0.0,
            sin,
            cos,
        }
    }

    fn project(&self, [x, y, z]: World) -> (Point, f32) {
        let (x, y) = (x * self.cos - y * self.sin, x * self.sin + y * self.cos);
        let scale = self.radius * (1.0 + 0.10 * z);
        let u = self.side * 0.5 + x * scale;
        let v = (self.side - self.inset) * (0.5 + y * scale / self.side);
        ([u, self.inset + v], z)
    }
}

// Generate the same spherical samples once for both products. Rotating the
// view moves every grain with its neighborhood and never resamples a cluster.
type Particle = (World, f32);
static DUST: LazyLock<Vec<Vec<Particle>>> = LazyLock::new(|| {
    let mut seed = 3426_u32;
    let mut sample = || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        seed as f32 / u32::MAX as f32
    };
    (0..=GROUPS.len() + HISTORY.len())
        .map(|_| {
            (0..320)
                .map(|_| {
                    let r = 0.015 + 0.44 * sample().powf(1.35);
                    let height = sample() * 2.0 - 1.0;
                    let radial = r * (1.0 - height * height).sqrt();
                    let (s, c) = (sample() * TAU).sin_cos();
                    let point = [radial * c, radial * s, r * height];
                    (point, sample())
                })
                .collect()
        })
        .collect()
});

fn bloom([x, y]: Point, r: f32, color: Color, power: f32) -> El {
    rune::el()
        .absolute(x - r, y - r)
        .size(r * 2.0, r * 2.0)
        .radial_gradient(
            [0.5, 0.5],
            r,
            [
                (0.0, color.alpha(power)),
                (0.12, color.alpha(power * 0.55)),
                (0.4, color.alpha(power * 0.15)),
                (1.0, color.alpha(0.0)),
            ],
        )
        .inert()
        .a11y_hidden()
}

fn dot(shape: Shape, [x, y]: Point, width: f32, color: Color) -> Shape {
    shape.line([x, y], [x + 0.01, y], width, LineCap::Round, color)
}

fn ring(shape: Shape, [x, y]: Point, r: f32, color: Color) -> Shape {
    let points: Vec<_> = (0..32)
        .map(|n| {
            let (s, c) = (TAU * n as f32 / 32.0).sin_cos();
            [x + c * r, y + s * r]
        })
        .collect();
    shape.stroke_with(points, true, 1.2, LineCap::Round, color)
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Target {
    Seed,
    Group(String),
    Match(String),
    Step(usize),
}

impl Target {
    fn activate(&self, session: &mut Session, follow: Option<&Destination>) {
        match self {
            Self::Seed => session.toggle_inlay(),
            Self::Group(id) => session.choose(id.clone()),
            Self::Match(id) => {
                if let Some(dest) =
                    follow.filter(|dest| &dest.id == id && session.inspected.as_ref() == Some(id))
                {
                    session.follow(dest);
                } else {
                    session.inspect(id.clone());
                }
            }
            Self::Step(index) => session.rewind(*index),
        }
    }
}

struct Marker {
    target: Target,
    name: String,
    point: Point,
    color: Color,
    lit: bool,
    label: Option<[f32; 4]>,
}

fn cluster(mut shape: Shape, camera: &Camera, index: usize, marker: &Marker) -> Shape {
    let scale = (camera.side / 450.0).clamp(0.72, 1.5);
    let gain = if marker.lit { 1.0 } else { 0.62 };
    let compact = camera.side < 320.0;
    let (quota, spread) = match marker.target {
        Target::Seed => (320, 0.92),
        Target::Group(_) => (200, 0.61),
        Target::Match(_) => (135, 0.50),
        Target::Step(_) => return shape,
    };
    let count = if compact { quota / 2 } else { quota };
    let [cx, cy] = camera.project([0.0; 3]).0;
    for &(world, light) in DUST[index].iter().take(count) {
        let ([x, y], z) = camera.project(world);
        let point = [
            marker.point[0] + (x - cx) * spread,
            marker.point[1] + (y - cy) * spread,
        ];
        let alpha = gain * (0.22 + 0.62 * light) * (0.84 + z * 0.32);
        let tint = marker.color.alpha(alpha.min(1.0));
        let width = scale * (0.65 + 2.1 * light.powi(5));
        if light > 0.94 {
            shape = dot(shape, point, width * 3.0, marker.color.alpha(alpha * 0.14));
        }
        shape = dot(shape, point, width, tint);
    }
    shape
}

// Fixed camera for the two source buttons flanking a shared chart. Reuse
// the cloud's static dust and palette without adding a second animation loop.
pub(super) fn endpoint(width: f32, tint: Color, pinned: bool) -> El {
    let height = (width * 0.72).clamp(66., 146.);
    let point = [width * 0.5, height * 0.5];
    let edge = [if pinned { width } else { 0. }, point[1]];
    let camera = Camera::new(height * 1.6, 0., 1.);
    let mut ink = Shape::new()
        .view_box(width, height)
        .stroke([point, edge], 4., tint.alpha(0.09))
        .stroke([point, edge], 1.2, tint.alpha(0.72));
    let marker = Marker {
        target: Target::Seed,
        name: String::new(),
        point,
        color: tint,
        lit: true,
        label: None,
    };
    ink = cluster(ink, &camera, usize::from(pinned), &marker);
    for radius in [12., 18., 24.] {
        ink = ring(ink, point, radius, tint.alpha(7. / radius));
    }
    ink = dot(ink, point, 15., tint);
    ink = dot(ink, point, 8., Color::WHITE);
    rune::el()
        .size(width, height)
        .inert()
        .a11y_hidden()
        .child(bloom(point, height * 0.48, tint, 0.64))
        .child(rune::canvas(ink).absolute(0., 0.).size(width, height))
}

// Straight, short offshoot for a real adjacent mark in a pinned comparison.
pub(super) fn branch(width: f32, left: bool) -> El {
    let tint = hex(MATCH);
    let point = [width * if left { 0.37 } else { 0.63 }, 30.];
    let ray = [[width * 0.5, 0.], point];
    let marker = Marker {
        target: Target::Match(String::new()),
        name: String::new(),
        point,
        color: tint,
        lit: true,
        label: None,
    };
    let ink = Shape::new()
        .view_box(width, 46.)
        .stroke(ray, 1., tint.alpha(0.55));
    let ink = cluster(ink, &Camera::new(95., 0., 1.), 2, &marker);
    let ink = ring(ink, point, 9., tint.alpha(0.65));
    let ink = dot(dot(ink, point, 9., tint), point, 4., Color::WHITE);
    rune::el()
        .size(width, 46.)
        .inert()
        .a11y_hidden()
        .child(bloom(point, 16., tint, 0.56))
        .child(rune::canvas(ink).absolute(0., 0.).size(width, 46.))
}

fn distance(a: Point, b: Point) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn pick(markers: &[Marker], point: Point, origin: Point) -> Option<&Target> {
    let [x, y] = point;
    let mut closest = 15.0;
    let mut hit = None;
    for marker in markers {
        if let Some([left, top, w, h]) = marker.label {
            if (left..=left + w).contains(&x) && (top..=top + h).contains(&y) {
                return Some(&marker.target);
            }
        }
        let d = distance(point, marker.point);
        if d < closest {
            closest = d;
            hit = Some(&marker.target);
        }
    }
    if hit.is_some() {
        return hit;
    }
    // Only real match links have selectable segments.
    closest = 5.0;
    for marker in markers {
        if !matches!(marker.target, Target::Match(_)) {
            continue;
        }
        let [a, b] = origin;
        let (dx, dy) = (marker.point[0] - a, marker.point[1] - b);
        let t = ((x - a) * dx + (y - b) * dy) / (dx * dx + dy * dy).max(0.01);
        let d = distance(point, [a + dx * t, b + dy * t]);
        if (0.0..=1.0).contains(&t) && d < closest {
            closest = d;
            hit = Some(&marker.target);
        }
    }
    hit
}

fn markers(
    camera: &Camera,
    nodes: Vec<(String, String)>,
    links: Vec<(String, String)>,
    active: usize,
    session: &Session,
) -> Vec<Marker> {
    let capacity = GROUPS.len() + 1;
    if active >= nodes.len().min(capacity) {
        return Vec::new();
    }
    let mut result = Vec::with_capacity(capacity + HISTORY.len() + 2);
    for (i, (id, name)) in nodes.into_iter().take(capacity).enumerate() {
        let (target, center, tint) = if i == active {
            (Target::Seed, [0.0; 3], FOCUS)
        } else {
            let slot = i - usize::from(i > active);
            (Target::Group(id), GROUPS[slot], GROUP)
        };
        result.push(Marker {
            target,
            name,
            point: camera.project(center).0,
            color: hex(tint),
            lit: i == active,
            label: None,
        });
    }
    // Keep the same three rows in place when guidance changes their rank.
    let mut ranked: Vec<_> = links.into_iter().take(HISTORY.len()).collect();
    let selected = ranked
        .iter()
        .find(|(id, _)| session.inspected.as_ref() == Some(id))
        .or_else(|| ranked.first())
        .map(|(id, _)| id.clone());
    ranked.sort_by(|a, b| a.0.cmp(&b.0));
    for (slot, (id, name)) in ranked.into_iter().enumerate() {
        let lit = selected.as_ref() == Some(&id);
        result.push(Marker {
            target: Target::Match(id),
            name,
            point: camera.project(HISTORY[slot]).0,
            color: hex(MATCH),
            lit,
            label: None,
        });
    }
    result
}

// Trail steps live in a fixed band above the rotating evidence. They are
// navigation history, never match candidates or contributors to ranking.
fn trail(markers: &mut Vec<Marker>, history: &[TrailStop], camera: &Camera) {
    let stops = &history[history.len().saturating_sub(2)..];
    let width = camera.side / stops.len().max(1) as f32;
    for (i, step) in stops.iter().enumerate() {
        let x = width * (i as f32 + 0.5);
        let compact = camera.side < 320.0;
        let y = if compact { 13.0 } else { 19.0 };
        let name = if compact {
            format!("↶ {}", step.label)
        } else {
            format!("↶ {} · {}", step.label, step.detail)
        };
        markers.push(Marker {
            target: Target::Step(step.index),
            name,
            point: [x, y],
            color: hex(TRAIL),
            lit: false,
            label: Some([
                x - width * 0.5 + 4.0,
                y + 14.0,
                width - 8.0,
                if compact { 22.0 } else { 28.0 },
            ]),
        });
    }
}

fn place(marker: &Marker, others: &[Marker], side: f32) -> Option<[f32; 4]> {
    let compact = side < 360.0;
    let h = if compact { 22.0 } else { 28.0 };
    let width = side * if compact { 0.42 } else { 0.46 };
    let preferred = (26.0 + marker.name.chars().count() as f32 * 7.2).min(width);
    let [x, y] = marker.point;
    let direction = if y >= side * 0.5 { 1.0 } else { -1.0 };
    let dy = if compact { 28.0 } else { 40.0 };
    let start = y + direction * dy - h * 0.5;
    // Try the full width first. In a crowded compact view, shorten the
    // visible text before hiding a label. The accessible name stays intact.
    for w in [preferred, preferred.min(58.0)] {
        for i in 0_usize..33 {
            let shift = i.div_ceil(2) as f32 * 6.0;
            let top = start + if i % 2 == 0 { -shift } else { shift };
            let top = top.clamp(4.0, side - h - 4.0);
            for left in [x - w * 0.5, x + 16.0, x - w - 16.0] {
                let left = left.clamp(4.0, side - w - 4.0);
                let overlaps = others.iter().any(|other| {
                    let [u, v] = other.point;
                    if (left - 10.0..=left + w + 10.0).contains(&u)
                        && (top - 10.0..=top + h + 10.0).contains(&v)
                    {
                        return true;
                    }
                    other.label.is_some_and(|[a, b, width, height]| {
                        a < left + w + 3.0
                            && a + width + 3.0 > left
                            && b < top + h + 3.0
                            && b + height + 3.0 > top
                    })
                });
                if !overlaps {
                    return Some([left, top, w, h]);
                }
            }
        }
    }
    None
}

fn badge(marker: &Marker, [x, y, w, h]: [f32; 4], kit: &Kit) -> El {
    let tint = marker.color;
    let foreground = if marker.lit { tint } else { kit.c.text_base };
    rune::row()
        .absolute(x, y)
        .size(w, h)
        .center()
        .gap(5.0)
        .radius(7.0)
        .fill(kit.c.layer_01)
        .border(1.0, tint.alpha(if marker.lit { 0.72 } else { 0.32 }))
        .child(rune::el().size(6.0, 6.0).radius(3.0).fill(tint))
        .child(
            rune::text(marker.name.clone())
                .font(rune::TextStyle {
                    size: if h < 25.0 { 11.0 } else { 12.0 },
                    line_height: 15.0,
                    ..kit.ty.small_medium
                })
                .color(foreground)
                .max_w(w - 23.0)
                .truncate(),
        )
}

// The labels sit above the drag layer. Each resolves the same source-keyed
// target as its core, including on keyboard activation.
fn buttons<S: 'static>(
    markers: &[Marker],
    kit: &Kit,
    access: Access<S>,
    follow: Option<Rc<Destination>>,
) -> Vec<El> {
    let mut labels: Vec<_> = markers.iter().collect();
    labels.sort_by_key(|marker| match marker.target {
        Target::Seed => 0,
        Target::Match(_) => 1,
        Target::Group(_) => 2,
        Target::Step(_) => 3,
    });
    let count = labels.len();
    let key = |i: usize| format!("discovery-node-{i}");
    let mut result = Vec::with_capacity(count);
    for (i, marker) in labels.into_iter().enumerate() {
        let target = marker.target.clone();
        let verb = match &target {
            Target::Seed => "Inspect evidence",
            Target::Match(id) if follow.as_ref().is_some_and(|d| &d.id == id) => "Follow match",
            Target::Match(_) => "Inspect match",
            Target::Group(_) => "Explore group",
            Target::Step(_) => "Return to step",
        };
        let name = format!("{verb} · {}", marker.name);
        let previous = key((i + count - 1) % count);
        let next = key((i + 1) % count);
        let destination = follow.clone();
        let activate = move |state: &mut S| {
            if let Some(session) = access(state) {
                target.activate(session, destination.as_deref());
            }
        };
        let press = activate.clone();
        // If a compact view has no space for the text, keep its core
        // keyboard-accessible with the same focus ring, help and action.
        let button = match marker.label {
            Some(rect) => badge(marker, rect, kit),
            None => {
                let [x, y] = marker.point;
                rune::el()
                    .absolute(x - 10.0, y - 10.0)
                    .size(20.0, 20.0)
                    .radius(10.0)
            }
        };
        let control = button
            .key(key(i))
            .role("button")
            .label(name.clone())
            .help(name)
            .focusable(true)
            .focus_ring(1.5, 1.0, kit.c.border_focus)
            .hover(marker.color.alpha(0.18))
            .press(marker.color.alpha(0.34))
            .on_press_tx(move |state: &mut S, _| press(state))
            .on_key(move |state: &mut S, event, tx| {
                if event.mods != Mods::default() {
                    return false;
                }
                match &event.key {
                    Key::Left => tx.focus(previous.as_str(), true),
                    Key::Right => tx.focus(next.as_str(), true),
                    key if *key == Key::Enter || matches!(key, Key::Text(s) if s == " ") => {
                        if !tx.key_repeat() {
                            activate(state);
                        }
                    }
                    _ => return false,
                }
                true
            });
        result.push(control);
    }
    result
}

fn draw(mut view: El, markers: &mut [Marker], origin: Point, side: f32, epoch: u64) -> El {
    let mut ink = Shape::new().view_box(side, side);
    let mut last = origin;
    for marker in markers.iter().rev() {
        if matches!(marker.target, Target::Step(_)) {
            ink = ink.stroke([last, marker.point], 1.3, marker.color.alpha(0.61));
            last = marker.point;
        }
    }
    for marker in markers.iter() {
        if matches!(marker.target, Target::Match(_)) {
            let line = [origin, marker.point];
            let alpha = if marker.lit { 0.95 } else { 0.37 };
            ink = ink.stroke(line, 5.0, marker.color.alpha(alpha * 0.12));
            ink = ink.stroke(line, 1.4, marker.color.alpha(alpha));
        }
    }
    // Reserve space for the selected neighborhood and match before placing
    // the other labels. Suppress a label if it would cover a selectable core.
    for lit in [true, false] {
        for i in 0..markers.len() {
            let marker = &markers[i];
            if marker.lit != lit || marker.label.is_some() {
                continue;
            }
            if let Some(rect @ [x, y, w, h]) = place(marker, markers, side) {
                let [u, v] = marker.point;
                let end = [u.clamp(x, x + w), v.clamp(y, y + h)];
                ink = ink.stroke([marker.point, end], 0.9, marker.color.alpha(0.55));
                markers[i].label = Some(rect);
            }
        }
    }
    for marker in markers.iter() {
        let p = marker.point;
        let tint = marker.color;
        let size = match marker.target {
            Target::Seed => 10.0,
            Target::Match(_) if marker.lit => 8.0,
            Target::Match(_) => 5.0,
            Target::Group(_) => 7.0,
            Target::Step(_) => 6.0,
        };
        let power = if marker.lit { 0.94 } else { 0.64 };
        view = view.child(bloom(p, size * 5.2, tint, power));
        if marker.lit {
            ink = ring(ink, p, size * 2.0, tint.alpha(0.35));
            ink = ring(ink, p, size * 2.7, tint.alpha(0.15));
        }
        ink = ring(ink, p, size * 1.2, tint);
        ink = dot(ink, p, size * 1.7, tint.alpha(0.48));
        ink = dot(ink, p, size, Color::WHITE);
    }
    view.child(canvas(ink, side, format!("discovery-sky-ink-{epoch}")))
}

fn canvas(shape: Shape, side: f32, key: String) -> El {
    rune::canvas(shape)
        .key(key)
        .absolute(0.0, 0.0)
        .size(side, side)
        .motion(rune::Spring::NONE)
        .inert()
        .a11y_hidden()
}

pub(super) fn sky<S: 'static>(
    side: f32,
    scene: Scene,
    access: Access<S>,
    session: &Session,
    kit: &Kit,
) -> El {
    let mut camera = Camera::new(side, session.turn, session.zoom);
    if !scene.history.is_empty() {
        camera.inset = if side < 320.0 { 55.0 } else { 74.0 };
    }
    let mut markers = markers(&camera, scene.nodes, scene.links, scene.active, session);
    let epoch = session.repaint_epoch;
    let view = rune::el()
        .key("discovery-sky")
        .size(side, side)
        .clip_rounded(10.0)
        .motion(rune::Spring::NONE)
        .fill(hex("#070A0F"));
    let Some(seed) = markers.get_mut(scene.active) else {
        return view;
    };
    seed.name = scene.seed;
    let origin = seed.point;
    let label = format!("{} · Drag to rotate or select a point", seed.name);
    let mut base = rune::el().size(side, side).absolute(0.0, 0.0);
    let mut dust = Shape::new().view_box(side, side);
    for (i, marker) in markers.iter().enumerate() {
        if session.isolated && !marker.lit && matches!(marker.target, Target::Group(_)) {
            continue;
        }
        let power = if marker.lit { 0.34 } else { 0.19 };
        base = base.child(bloom(marker.point, side * 0.24, marker.color, power));
        dust = cluster(dust, &camera, i, marker);
    }
    if session.isolated {
        markers.retain(|m| m.lit || matches!(m.target, Target::Match(_)));
    }
    trail(&mut markers, &scene.history, &camera);
    let base = base.child(canvas(dust, side, format!("discovery-sky-dust-{epoch}")));
    let layer = draw(base, &mut markers, origin, side, epoch);
    let follow = scene.follow.map(Rc::new);
    let controls = buttons(&markers, kit, access, follow.clone());
    let layer = layer.on_drag(move |state: &mut S, drag, _| {
        let Some(session) = access(state) else {
            return;
        };
        match drag.phase {
            rune::Phase::Down => drag.data = session.turn,
            rune::Phase::Move => session.turn = drag.data + drag.dx * 0.012,
            rune::Phase::Up if drag.cancelled() => session.turn = drag.data,
            rune::Phase::Up if drag.dx.hypot(drag.dy) < 4.0 => {
                session.turn = drag.data;
                let p = [drag.x * side / drag.w, drag.y * side / drag.h];
                if let Some(target) = pick(&markers, p, origin) {
                    target.activate(session, follow.as_deref());
                }
            }
            _ => {}
        }
    });
    view.role("group")
        .label(label)
        .child(layer)
        .children(controls)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(ids: &[&str]) -> Vec<(String, String)> {
        ids.iter()
            .map(|id| (id.to_string(), "Repeated label".to_owned()))
            .collect()
    }

    #[test]
    fn orbit_anchors_the_active_seed_and_keeps_every_target_pickable() {
        for side in [180.0, 320.0, 480.0] {
            for turn in [0.0, 1.5, 3.9] {
                let camera = Camera::new(side, turn, 1.5);
                let scene = markers(
                    &camera,
                    rows(&["a", "b", "c", "d", "e", "f"]),
                    rows(&["first", "second", "third"]),
                    4,
                    &Session::default(),
                );
                let center = [side * 0.5; 2];
                assert_eq!(pick(&scene, center, center), Some(&Target::Seed));
                for marker in &scene {
                    assert!(marker
                        .point
                        .iter()
                        .all(|&v| (10.0..side - 10.0).contains(&v)));
                    assert_eq!(pick(&scene, marker.point, center), Some(&marker.target));
                }
            }
        }
    }

    #[test]
    fn trail_labels_and_cores_rewind_to_the_actual_prior_visit() {
        let mut session = Session::default();
        for id in ["one", "two", "three"] {
            session.choose(id.into());
        }
        let mut camera = Camera::new(260.0, 0.0, 1.0);
        camera.inset = 55.0;
        let mut scene = markers(&camera, rows(&["three"]), vec![], 0, &session);
        let origin = scene[0].point;
        let steps: Vec<_> = (0..3)
            .map(|index| TrailStop {
                index,
                label: "Same label".into(),
                detail: "Same detail".into(),
            })
            .collect();
        trail(&mut scene, &steps, &camera);
        assert_eq!(scene.len(), 3);
        for (i, step) in scene.iter().enumerate().skip(1) {
            let [x, y, w, h] = step.label.expect("trail label");
            let label = [x + w * 0.5, y + h * 0.5];
            assert_eq!(pick(&scene, label, origin), Some(&Target::Step(i)));
            assert_eq!(pick(&scene, step.point, origin), Some(&Target::Step(i)));
        }
        scene[1].target.activate(&mut session, None);
        assert_eq!(session.path.group.as_deref(), Some("one"));
        assert_eq!(session.undo.len(), 1);
    }

    #[test]
    fn only_a_second_selection_of_the_inspected_match_can_follow_it() {
        let mut session = Session::default();
        let destination = Destination {
            group: "group".into(),
            id: "b".into(),
            rare: false,
            page: 1,
        };
        let target = Target::Match("b".into());
        target.activate(&mut session, Some(&destination));
        assert_eq!(session.inspected.as_deref(), Some("b"));
        assert!(session.path.seed.is_none());
        target.activate(&mut session, Some(&destination));
        assert_eq!(session.path.seed.as_deref(), Some("b"));
        assert_eq!(session.page, 1);
        assert!(session.inspected.is_none());
        Target::Seed.activate(&mut session, None);
        assert!(session.inlay);
    }

    #[test]
    fn rotating_and_reranking_preserve_the_picked_source_id() {
        let mut session = Session::default();
        session.inspect("b".to_owned());
        for turn in [0.0, 1.2, 3.5] {
            let camera = Camera::new(320.0, turn, 1.0);
            let position = camera.project(HISTORY[1]).0;
            for order in [["c", "a", "b"], ["b", "c", "a"]] {
                let nodes = rows(&["first", "second"]);
                let scene = markers(&camera, nodes, rows(&order), 1, &session);
                let origin = scene[1].point;
                assert_eq!(pick(&scene, origin, origin), Some(&scene[1].target));
                let target = Target::Match("b".to_owned());
                assert_eq!(pick(&scene, position, origin), Some(&target));
                assert!(scene.iter().any(|m| m.target == target && m.lit));
                assert!(pick(&scene, [0.0, 0.0], origin).is_none());
            }
        }
    }

    #[test]
    fn compact_labels_remain_pickable_without_covering_their_cores() {
        let session = Session::default();
        for zoom in [0.75, 1.0, 1.5] {
            let camera = Camera::new(220.0, 0.6, zoom);
            let nodes = rows(&["a", "b", "c", "d", "e", "f"]);
            let links = rows(&["first", "second", "third"]);
            let mut scene = markers(&camera, nodes, links, 0, &session);
            let origin = scene[0].point;
            for i in [0, 6] {
                let rect = place(&scene[i], &scene, camera.side).expect("room for selection");
                let [x, y, w, h] = rect;
                scene[i].label = Some(rect);
                let center = [x + w * 0.5, y + h * 0.5];
                let target = Some(&scene[i].target);
                assert_eq!(pick(&scene, center, origin), target);
                assert_eq!(pick(&scene, scene[i].point, origin), target);
            }
        }
    }

    #[test]
    fn only_the_projected_match_segment_opens_that_observation() {
        let camera = Camera::new(360.0, 0.0, 1.0);
        let nodes = rows(&["group", "other"]);
        let scene = markers(&camera, nodes, rows(&["row"]), 0, &Session::default());
        let origin = scene[0].point;
        let [x, y] = origin;
        let midpoint = |[u, v]: Point| [(x + u) * 0.5, (y + v) * 0.5];
        assert_eq!(scene.len(), 3);
        assert!(pick(&scene, midpoint(scene[1].point), origin).is_none());
        let linked = pick(&scene, midpoint(scene[2].point), origin);
        assert_eq!(linked, Some(&Target::Match("row".into())));
    }
}
