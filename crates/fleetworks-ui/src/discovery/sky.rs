//! The dust is decorative. Only a projected group, trace stage or supplied
//! historical row can become a target, and painting and picking share geometry.

use super::{Access, Session};
use crate::theme::hex;
use rune::{Color, El, LineCap, Shape};
use rune_kit::Kit;
use std::f32::consts::TAU;
use std::sync::LazyLock;

type World = [f32; 3];
type Point = [f32; 2];

const CENTERS: [World; 6] = [
    [-0.46, -0.23, 0.16],
    [0.22, -0.57, -0.06],
    [0.62, 0.09, 0.01],
    [0.13, 0.57, 0.15],
    [-0.49, 0.39, -0.14],
    [-0.08, -0.04, 0.40],
];
const HISTORY: [World; 3] = [
    [0.17, 0.0, -0.19],
    [-0.26, 0.23, 0.10],
    [-0.13, -0.36, 0.08],
];
pub(super) const STAGES: [&str; 5] = [
    "Perception",
    "Memory",
    "Association",
    "Prediction",
    "Attention",
];
const PALETTE: [&str; 6] = [
    "#FFBF60", "#56DCD9", "#ACA2FF", "#6CAEFF", "#83E2AE", "#E599C3",
];
const STAGE_COLORS: [usize; 5] = [1, 2, 0, 3, 4];

struct Camera {
    side: f32,
    radius: f32,
    sin: f32,
    cos: f32,
}

impl Camera {
    fn new(side: f32, turn: f32, zoom: f32) -> Self {
        let (sin, cos) = turn.sin_cos();
        Self {
            side,
            radius: side * 0.46 * zoom,
            sin,
            cos,
        }
    }

    fn project(&self, [x, y, z]: World) -> (Point, f32) {
        let (x, z) = (x * self.cos + z * self.sin, z * self.cos - x * self.sin);
        let scale = self.radius * (1.0 + 0.155 * z);
        let mid = self.side * 0.5;
        ([mid + x * scale, mid + y * scale], z)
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
    CENTERS
        .iter()
        .map(|&[x, y, z]| {
            (0..320)
                .map(|_| {
                    let r = 0.015 + 0.44 * sample().powf(1.35);
                    let height = sample() * 2.0 - 1.0;
                    let radial = r * (1.0 - height * height).sqrt();
                    let (s, c) = (sample() * TAU).sin_cos();
                    let point = [x + radial * c, y + radial * s, z + r * height];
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

#[derive(Debug, Eq, PartialEq)]
enum Target {
    Group(String),
    Stage(usize),
    Match(String),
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
    let quota = if camera.side < 320.0 { 150 } else { 320 };
    for (i, &(world, light)) in DUST[index].iter().take(quota).enumerate() {
        let (point, z) = camera.project(world);
        let alpha = gain * (0.22 + 0.62 * light) * (0.84 + z * 0.32);
        let tint = marker.color.alpha(alpha.min(1.0));
        let width = scale * (0.65 + 2.1 * light.powi(5));
        if i % 11 == 0 {
            let elbow = std::array::from_fn(|k| {
                CENTERS[index][k] * 0.45 + world[k] * 0.55 + 0.12 * (light - 0.5)
            });
            let ray = [marker.point, camera.project(elbow).0, point];
            shape = shape.stroke(ray, 0.7, marker.color.alpha(alpha * 0.45));
        }
        if light > 0.94 {
            shape = dot(shape, point, width * 3.0, marker.color.alpha(alpha * 0.14));
        }
        shape = dot(shape, point, width, tint);
    }
    shape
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
    // Only real history links have selectable segments. The activity track
    // and decorative rays do not resolve to observations.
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
    let mut result = Vec::with_capacity(CENTERS.len() + HISTORY.len());
    if session.activity {
        for (i, name) in STAGES.iter().enumerate() {
            result.push(Marker {
                target: Target::Stage(i),
                name: name.to_string(),
                point: camera.project(CENTERS[i]).0,
                color: hex(PALETTE[STAGE_COLORS[i]]),
                lit: i == session.step,
                label: None,
            });
        }
        return result;
    }
    for (i, (id, name)) in nodes.into_iter().take(CENTERS.len()).enumerate() {
        result.push(Marker {
            target: Target::Group(id),
            name,
            point: camera.project(CENTERS[i]).0,
            color: hex(PALETTE[i]),
            lit: i == active,
            label: None,
        });
    }
    if active >= result.len() {
        return result;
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
            color: hex(if lit { "#54F2EB" } else { "#B4E5E9" }),
            lit,
            label: None,
        });
    }
    result
}

fn place(marker: &Marker, others: &[Marker], side: f32) -> Option<[f32; 4]> {
    let compact = side < 360.0;
    let h = if compact { 22.0 } else { 28.0 };
    let width = side * if compact { 0.42 } else { 0.46 };
    let w = (26.0 + marker.name.chars().count() as f32 * 7.2).min(width);
    let [x, y] = marker.point;
    let direction = if y > side * 0.5 { 1.0 } else { -1.0 };
    let dy = if compact { 28.0 } else { 40.0 };
    let start = y + direction * dy - h * 0.5;
    for i in 0_usize..17 {
        let shift = i.div_ceil(2) as f32 * (h + 4.0);
        let top = start + if i % 2 == 0 { -shift } else { shift };
        let top = top.clamp(4.0, side - h - 4.0);
        for right in [x > side * 0.5, x <= side * 0.5] {
            let left = if right { x + 16.0 } else { x - w - 16.0 };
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
        .inert()
        .a11y_hidden()
}

fn draw(mut view: El, markers: &mut [Marker], origin: Point, side: f32, kit: &Kit) -> El {
    let mut ink = Shape::new().view_box(side, side);
    let mut previous = None;
    for marker in markers.iter() {
        let from = match marker.target {
            Target::Match(_) => Some(origin),
            Target::Stage(_) => previous.replace(marker.point),
            Target::Group(_) => None,
        };
        if let Some(start) = from {
            let line = [start, marker.point];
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
            if marker.lit != lit || (!lit && matches!(marker.target, Target::Match(_))) {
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
        let history = matches!(marker.target, Target::Match(_));
        let size = if history {
            5.0
        } else if marker.lit {
            10.0
        } else {
            7.0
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
    let labels = markers
        .iter()
        .filter_map(|m| m.label.map(|r| badge(m, r, kit)));
    view.child(canvas(ink, side)).children(labels)
}

fn canvas(shape: Shape, side: f32) -> El {
    rune::canvas(shape)
        .absolute(0.0, 0.0)
        .size(side, side)
        .inert()
        .a11y_hidden()
}

pub(super) fn sky<S: 'static>(
    side: f32,
    nodes: Vec<(String, String)>,
    links: Vec<(String, String)>,
    active: usize,
    access: Access<S>,
    session: &Session,
    kit: &Kit,
) -> El {
    let camera = Camera::new(side, session.turn, session.zoom);
    let mut markers = markers(&camera, nodes, links, active, session);
    let mut view = rune::el()
        .key("discovery-sky")
        .size(side, side)
        .clip_rounded(10.0)
        .motion(rune::Spring::NONE)
        .fill(hex("#070A0F"));
    let mut dust = Shape::new().view_box(side, side);
    for (i, marker) in markers.iter().enumerate() {
        if matches!(marker.target, Target::Match(_)) || (session.isolated && !marker.lit) {
            continue;
        }
        let power = if marker.lit { 0.34 } else { 0.19 };
        view = view.child(bloom(marker.point, side * 0.32, marker.color, power));
        dust = cluster(dust, &camera, i, marker);
    }
    if session.isolated {
        markers.retain(|m| m.lit || matches!(m.target, Target::Match(_)));
    }
    let Some(selected) = markers.iter().find(|m| m.lit) else {
        return view.child(canvas(dust, side));
    };
    let origin = selected.point;
    let label = format!("{} · Drag to rotate or select a point", selected.name);
    let base = view.child(canvas(dust, side));
    draw(base, &mut markers, origin, side, kit)
        .role("img")
        .label(label)
        .on_drag(move |state: &mut S, drag, _| {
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
                    match pick(&markers, p, origin) {
                        Some(Target::Group(id)) => session.choose(id.clone()),
                        Some(Target::Match(id)) => session.inspect(id.clone()),
                        Some(Target::Stage(i)) => session.step = *i,
                        None => {}
                    }
                }
                _ => {}
            }
        })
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
    fn activity_replaces_all_evidence_targets_including_links() {
        let session = Session {
            activity: true,
            ..Session::default()
        };
        let camera = Camera::new(220.0, 1.0, 1.5);
        let scene = markers(&camera, rows(&["group"]), rows(&["row"]), 0, &session);
        let origin = scene[session.step].point;
        assert_eq!(scene.len(), STAGES.len());
        for (index, marker) in scene.iter().enumerate() {
            let target = Target::Stage(index);
            assert_eq!(pick(&scene, marker.point, origin), Some(&target));
            assert_eq!(marker.lit, index == session.step);
        }
    }
}
