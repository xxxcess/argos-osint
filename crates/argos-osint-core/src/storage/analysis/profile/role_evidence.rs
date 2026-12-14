//! Bounded, role-specific evidence for second-generation sampled models.
//! All counts use co-present cells. No header or cell text enters the model.
use std::collections::BTreeMap;

use super::{Checkpoint, ProductBuildConfig, ValueKind};
use fleetworks_contracts::analysis::Lens;

struct Association {
    forward: f32,
    backward: f32,
    repeat: f32,
    bijective: bool,
}

fn association(p: &Checkpoint, a: usize, b: usize) -> Option<Association> {
    let mut counts = BTreeMap::<(u32, u32), usize>::new();
    let mut n = 0;
    for row in p.joint_sample.0.values() {
        if row.supports(a, ValueKind::Present) && row.supports(b, ValueKind::Present) {
            *counts
                .entry((*row.fingerprints.get(a)?, *row.fingerprints.get(b)?))
                .or_default() += 1;
            n += 1;
        }
    }
    if n < 2 {
        return None;
    }
    let mut left = BTreeMap::<u32, usize>::new();
    let mut right = BTreeMap::<u32, usize>::new();
    let mut repeat = 0;
    for ((x, y), count) in counts {
        let l = left.entry(x).or_default();
        *l = count.max(*l);
        let r = right.entry(y).or_default();
        *r = count.max(*r);
        if count > 1 {
            repeat += count;
        }
    }
    let forward = left.values().sum::<usize>();
    let backward = right.values().sum::<usize>();
    Some(Association {
        forward: forward as f32 / n as f32,
        backward: backward as f32 / n as f32,
        repeat: repeat as f32 / n as f32,
        bijective: forward == n && backward == n && repeat > 1 && left.len() > 1,
    })
}

pub(super) fn features(p: &Checkpoint, config: &ProductBuildConfig) -> Option<[f32; 8]> {
    let s = &config.scope;
    let find = |name: &str| p.columns.iter().position(|c| c.column.name == name);
    let link = config.lens == Lens::EntityLinkReview;
    let (x, y) = if link {
        (find(s.fields.first()?)?, find(s.fields.get(1)?)?)
    } else {
        (
            find(s.target_field.as_deref()?)?,
            find(s.group_field.as_deref()?)?,
        )
    };
    let a = association(p, x, y)?;
    if link {
        let width = |i: usize| {
            let field = &p.columns[i];
            field.value_bytes as f32
                / p.rows_profiled.saturating_sub(field.column.missing).max(1) as f32
        };
        let (u, v) = (width(x), width(y));
        if u == 0. || v == 0. {
            return None;
        }
        return Some([
            u.min(v) / u.max(v),
            a.forward.min(a.backward),
            a.repeat,
            f32::from(a.bijective),
            0.,
            0.,
            0.,
            0.,
        ]);
    }
    // A second measure with the same repeated partition can be a scaled
    // copy. Unique counters do not count as evidence of duplication.
    let alias = p.columns.iter().enumerate().any(|(i, c)| {
        i != x
            && c.column.numeric > 0
            && c.column.distinct_at_least == p.columns[x].column.distinct_at_least
            && c.column.missing == p.columns[x].column.missing
            && association(p, x, i).is_some_and(|other| other.bijective)
    });
    Some([
        0.,
        0.,
        0.,
        0.,
        a.forward,
        a.backward,
        a.repeat,
        f32::from(alias),
    ])
}
