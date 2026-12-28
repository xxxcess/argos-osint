//! Two illustrative routes through the same five primitive roles. Only the
//! endpoints and the recorded choices are ranked. Positions encode no score.
use super::{bloom, canvas, distance, dot, formation, layer, space::noise, Camera, Point};
use crate::cloud::decision::{Replay, COLORS};
use crate::{theme, State};
use rune::{El, LineCap};
use rune_kit::Kit;

struct Branch {
    index: usize,
    points: [Point; 5],
    front: f32,
    power: f32,
}

impl Branch {
    fn new(r: &Replay, index: usize) -> Self {
        let sign = if index == 0 { -1. } else { 1. };
        let camera = Camera::new(r.turn + 0.26);
        let points = [
            [0., -0.76, 0.14],
            [-0.06, -0.37, -0.26],
            [sign * 0.46, -0.14, sign * 0.25],
            [sign * 0.62, 0.30, 0.12],
            [sign * 0.31, 0.66, -sign * 0.15],
        ]
        .map(|p| camera.project(p).0);
        // Rerun the selected route at settlement, leaving the losing route
        // visible for comparison. Never interpolate a numerical model score.
        let winner = r.leader();
        let front = if r.stage == (index ^ r.first()) {
            (r.progress * 5.4).min(4.)
        } else {
            4.
        };
        let power = match r.focus {
            Some(focus) if focus != index => 0.18,
            Some(_) => 1.,
            None if r.stage == 2 && winner != Some(index) => 1. - r.progress.min(0.65),
            _ => 1.,
        };
        Self {
            index,
            points,
            front,
            power,
        }
    }

    fn segment(&self, i: usize) -> Option<[Point; 2]> {
        if i as f32 >= self.front {
            return None;
        }
        let a = self.points[i];
        let b = self.points[i + 1];
        let t = (self.front - i as f32).min(1.);
        Some([
            a,
            std::array::from_fn(|axis| a[axis] + (b[axis] - a[axis]) * t),
        ])
    }

    // The common source and first hop support both options. A click there
    // clears a branch selection instead of arbitrarily choosing a winner.
    fn distance(&self, p: Point) -> f32 {
        (1..4)
            .filter_map(|i| self.segment(i))
            .map(|[a, b]| {
                let [u, v] = [b[0] - a[0], b[1] - a[1]];
                let t = (((p[0] - a[0]) * u + (p[1] - a[1]) * v) / (u * u + v * v).max(1e-8))
                    .clamp(0., 1.);
                distance(p, [a[0] + t * u, a[1] + t * v])
            })
            .fold(f32::INFINITY, f32::min)
    }
}

fn routes(r: &Replay) -> impl Iterator<Item = Branch> + '_ {
    (0..=usize::from(r.stage > 0)).map(|index| Branch::new(r, index ^ r.first()))
}

fn pick(r: &Replay, point: Point, side: f32) -> Option<usize> {
    let mut closest = 10. / side;
    let mut hit = None;
    for branch in routes(r) {
        if distance(point, branch.points[1]) < 6. / side {
            return None;
        }
        let d = branch.distance(point);
        if d < closest {
            hit = Some(branch.index);
            closest = d;
        }
    }
    hit
}

pub(in crate::cloud) fn projection(r: &Replay, side: f32, kit: &Kit) -> El {
    let mut sky = rune::el().size(side, side).motion(rune::Spring::NONE);
    let mut dust = layer();
    let mut lines = layer();
    let mut markers = Vec::new();
    let scale = (side / 320.).clamp(0.74, 1.7);
    let white = theme::hex("#f5feff");
    for b in routes(r) {
        let tint = theme::hex(COLORS[b.index]);
        let selected = r.focus == Some(b.index)
            || (r.focus.is_none() && r.stage == 2 && r.leader() == Some(b.index));
        for (i, &point) in b.points.iter().enumerate() {
            if b.index != r.first() && i < 2 {
                continue;
            }
            let strength = if i < 2 { 1. } else { b.power };
            let lit = b.front >= i as f32;
            let intensity = if lit { strength } else { 0.13 };
            let primitive = theme::hex(formation::ARMS[i].1);
            let color = if i < 2 { primitive } else { tint };
            sky = sky.child(bloom(point, 46. * scale, side, color, intensity * 0.66));
            for n in 0..128 {
                let seed = ((b.index * 5 + i) * 128 + n) * 4;
                let radius = noise(seed).powf(0.8) * 0.154;
                let (s, c) = (std::f32::consts::TAU * noise(seed + 1)).sin_cos();
                let location = [point[0] + radius * c, point[1] + radius * s * 0.84];
                let light = noise(seed + 2);
                let hue = if n % 3 == 0 { primitive } else { color };
                dust = dot(
                    dust,
                    location,
                    scale * (0.68 + 1.48 * light.powi(5)),
                    hue.alpha((0.26 + light * 0.72) * intensity),
                );
            }
            if lit {
                lines = dot(lines, point, scale * 13., color.alpha(intensity * 0.2));
                lines = dot(lines, point, scale * 7., color.alpha(intensity));
                lines = dot(lines, point, scale * 3.3, white.alpha(intensity));
                if i == 4 {
                    let label = if b.index == 0 { "A" } else { "B" };
                    markers.push(
                        rune::text(label)
                            .font(kit.ty.ui_medium)
                            .color(color)
                            .absolute(point[0] * side - 4., point[1] * side + 8.)
                            .inert()
                            .a11y_hidden(),
                    );
                }
            }
        }
        for i in 0..4 {
            if i == 0 && b.index != r.first() {
                continue;
            }
            let Some([a, end]) = b.segment(i) else {
                continue;
            };
            let color = if i == 0 {
                theme::hex(formation::ARMS[1].1)
            } else {
                tint
            };
            let strength = if i == 0 { 1. } else { b.power };
            for n in 0..60 {
                let seed = ((i * 2 + b.index) * 60 + n) * 4;
                let t = noise(seed);
                let position = std::array::from_fn(|axis| {
                    a[axis] + (end[axis] - a[axis]) * t + 0.047 * (noise(seed + axis + 1) - 0.5)
                });
                dust = dot(dust, position, scale * 1.1, color.alpha(strength * 0.47));
            }
            let width = if selected && i > 0 { 2.2 } else { 1.2 };
            lines = lines
                .line(
                    a,
                    end,
                    scale * 6.,
                    LineCap::Round,
                    color.alpha(strength * 0.11),
                )
                .line(
                    a,
                    end,
                    scale * width,
                    LineCap::Round,
                    color.alpha(strength * 0.93),
                );
        }
        let pulse = if r.stage == 2 && r.leader() == Some(b.index) {
            r.progress * 5.4
        } else if r.stage == (b.index ^ r.first()) {
            b.front
        } else {
            4.
        };
        if pulse < 4. {
            let i = pulse.floor() as usize;
            let at = |t: f32| {
                std::array::from_fn(|axis| {
                    b.points[i][axis] + (b.points[i + 1][axis] - b.points[i][axis]) * t
                })
            };
            let tip = at(pulse.fract());
            let tail = at((pulse.fract() - 0.3).max(0.));
            lines = lines.line(tail, tip, scale * 3., LineCap::Round, white);
            lines = dot(lines, tip, scale * 5.8, white);
            sky = sky.child(bloom(tip, 20. * scale, side, tint, 1.));
        }
    }
    sky = sky.child(canvas(dust, side)).child(canvas(lines, side));
    for label in markers {
        sky = sky.child(label);
    }
    let label = if r.receipt.is_some() {
        "Live decision. Illustrative routes through Perception, Memory, Association, Prediction and Attention. Drag to rotate or select a route."
    } else {
        "Simulated routes through Perception, Memory, Association, Prediction and Attention. Drag to rotate or select a route."
    };
    sky.key("decision-branches")
        .role("img")
        .label(label)
        .on_drag(|s: &mut State, drag, tx| {
            let Some(play) = &mut s.cloud.decision else {
                return;
            };
            match drag.phase {
                rune::Phase::Down => drag.data = play.turn,
                rune::Phase::Move => {
                    play.follow = false;
                    play.turn = drag.data + drag.dx * 0.012;
                }
                rune::Phase::Up if drag.cancelled() => play.turn = drag.data,
                rune::Phase::Up if drag.dx.hypot(drag.dy) < 4. => {
                    let hit = pick(play, [drag.x / drag.w, drag.y / drag.h], drag.w);
                    play.select(hit);
                    if let Some(i) = hit {
                        tx.scroll_into_view(format!("decision-option-{i}"));
                    }
                }
                _ => {}
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn selecting_a_visible_branch_follows_rotation_and_replay_resets_choice() {
        let mut state = crate::tests::registered_fixture();
        state.fixture_venture("cloud-detail");
        let mut rt = Runtime::new(state, crate::app::view, (1366., 820.), Env::new(true, 1.));
        rt.poll = crate::app::spec().poll;
        rt.frame(0.);
        rt.frame(0.02);
        rt.update(|s, tx| s.start_decision(0, tx));
        rt.frame(0.1);
        assert!(rt.state.cloud.decision.as_ref().unwrap().playing());
        let (x, y) = rt.find("decision-stage-1").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.3);
        rt.update(|s, _| s.cloud.decision.as_mut().unwrap().turn = 0.32);
        rt.frame(0.02);
        let play = rt.state.cloud.decision.as_ref().unwrap();
        assert_eq!(play.stage, 1);
        assert!(!play.playing());
        let point = Branch::new(play, 1).points[3];
        let ([left, top, w, h], _) = rt.presented("decision-branches").unwrap();
        let (x, y) = (left + point[0] * w, top + point[1] * h);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        assert_eq!(rt.state.cloud.decision.as_ref().unwrap().focus, Some(1));
        let (x, y) = rt.find("decision-replay").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        let play = rt.state.cloud.decision.as_ref().unwrap();
        assert_eq!(play.stage, 0);
        assert!(play.focus.is_none() && play.playing());
    }
}
