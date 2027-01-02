//! Grouping and retrieval use the observations, independently of the drawing.

use std::collections::{BTreeMap, BTreeSet};

use super::Observation;

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Path {
    pub group: Option<String>,
    pub seed: Option<String>,
    // Only an untouched filter may fall back to rare leads for a sparse window.
    pub rare: Option<bool>,
    pub custom: bool,
    pub priority: Option<usize>,
    pub strict: bool,
    pub voted_seed: Option<String>,
    pub votes: BTreeMap<String, i8>,
}

#[derive(Clone, Copy)]
pub(super) struct Sample<'a> {
    pub row: &'a Observation,
    pub gap: Option<u64>,
    pub source_index: usize,
}

impl<'a> Sample<'a> {
    fn identity(self) -> Option<&'a str> {
        self.row
            .identity
            .as_deref()
            .filter(|id| !id.trim().is_empty())
    }
}

pub(super) struct Group<'a> {
    pub key: String,
    pub name: String,
    pub members: Vec<Sample<'a>>,
}

pub(super) struct Hit<'a> {
    pub sample: Sample<'a>,
    pub traits: [Option<f64>; 3],
    pub score: f64,
}

pub(super) struct Destination {
    pub group: String,
    pub id: String,
    pub rare: bool,
    pub page: usize,
}

pub(super) struct Analysis<'a> {
    pub count: usize,
    pub samples: Vec<Sample<'a>>,
    pub expired: bool,
    pub rare: bool,
    pub groups: Vec<Group<'a>>,
    alternate: Vec<Group<'a>>,
    pub active: usize,
    pub seed: Option<Sample<'a>>,
    pub automatic: Vec<Hit<'a>>,
    pub matches: Vec<Hit<'a>>,
    pub weights: [f64; 3],
    pub available: [bool; 3],
    pub feedback: usize,
}

fn measure(row: &Observation) -> Option<f64> {
    row.value.filter(|v| v.is_finite())
}

fn samples(rows: &[Observation]) -> Vec<Sample<'_>> {
    let mut counts = BTreeMap::new();
    for row in rows {
        *counts.entry(row.id.as_str()).or_insert(0) += 1;
    }
    let mut ordered: Vec<_> = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| !r.id.is_empty() && !r.kind.is_empty() && counts[r.id.as_str()] == 1)
        .collect();
    ordered.sort_by_key(|&(_, r)| (r.at_ms, r.id.as_str()));
    let mut times = BTreeMap::new();
    let mut result = Vec::new();
    for (source_index, row) in ordered {
        // Equal-time records have no known ordering. Use the preceding distinct time.
        let gap = row.at_ms.and_then(|now| {
            let entry = times.entry(&row.kind).or_insert((now, None));
            if now > entry.0 {
                *entry = (now, Some(now.abs_diff(entry.0)));
            }
            entry.1
        });
        result.push(Sample {
            row,
            gap,
            source_index,
        });
    }
    result.reverse();
    result
}

fn neighborhoods<'a>(rows: &[Sample<'a>]) -> (Vec<Group<'a>>, Vec<Group<'a>>) {
    let mut kinds = BTreeMap::new();
    let mut ids = BTreeMap::new();
    for &sample in rows {
        kinds
            .entry(&sample.row.kind)
            .or_insert_with(Vec::new)
            .push(sample);
        if let Some(id) = sample.identity() {
            ids.entry(id).or_insert_with(Vec::new).push(sample);
        }
    }
    let mut pool = Vec::new();
    for (name, members) in kinds {
        // Split only on measured variation. Keep ties together and missing data out.
        for axis in ["Gap", "Value"] {
            let feature = |s: &Sample<'_>| match axis {
                "Gap" => s.gap.map(|ms| ms as f64),
                _ => measure(s.row),
            };
            let mut values: Vec<_> = members.iter().filter_map(feature).collect();
            if values.len() < 3 {
                continue;
            }
            values.sort_by(f64::total_cmp);
            let middle = values[values.len() / 2];
            for upper in [false, true] {
                let band: Vec<_> = members
                    .iter()
                    .copied()
                    .filter(|s| {
                        feature(s).is_some_and(|v| if upper { v > middle } else { v < middle })
                    })
                    .collect();
                let side = if upper { "above" } else { "below" };
                pool.push(Group {
                    key: format!("{axis}/{side}/{name}"),
                    name: format!("{axis} {side} median · {name}"),
                    members: band,
                });
            }
        }
        pool.push(Group {
            key: format!("kind/{name}"),
            name: name.clone(),
            members,
        });
    }
    for (id, members) in ids {
        if members.len() >= 2 {
            pool.push(Group {
                key: format!("id/{id}"),
                name: format!("Shared ID · {}", members[0].row.label),
                members,
            });
        }
    }
    let (recurring, rare) = pool
        .into_iter()
        .filter(|g| !g.members.is_empty())
        .partition(|g| g.members.len() >= 3);
    (ordered(recurring), ordered(rare))
}

fn ordered(mut pool: Vec<Group<'_>>) -> Vec<Group<'_>> {
    pool.sort_by(|a, b| {
        b.members
            .len()
            .cmp(&a.members.len())
            .then_with(|| a.key.cmp(&b.key))
    });
    // Prefer coverage before overlapping bands, and collapse identical member sets.
    let mut seen = BTreeSet::new();
    let mut covered: BTreeSet<&String> = BTreeSet::new();
    let mut result = Vec::new();
    let mut extra = Vec::new();
    for group in pool {
        let keys: Vec<_> = group.members.iter().map(|s| &s.row.id).collect();
        if !seen.insert(keys.clone()) {
            continue;
        }
        if keys.iter().any(|key| !covered.contains(*key)) {
            covered.extend(keys);
            result.push(group);
        } else {
            extra.push(group);
        }
    }
    result.extend(extra);
    result
}

fn similarity(a: f64, b: f64) -> f64 {
    let scale = a.abs().max(b.abs());
    if scale == 0. {
        1.
    } else {
        (1. - (a / scale - b / scale).abs()).max(0.)
    }
}

fn compare<'a>(seed: Sample<'a>, sample: Sample<'a>) -> Option<Hit<'a>> {
    let a = seed.row;
    let b = sample.row;
    if a.id == b.id {
        return None;
    }
    match (a.at_ms, b.at_ms) {
        (Some(now), Some(then)) if then < now => {}
        (None, None) => {}
        _ => return None,
    }
    let id = seed
        .identity()
        .zip(sample.identity())
        .map(|(x, y)| u8::from(x == y) as f64);
    let mut traits = [None, id, None];
    if a.kind == b.kind {
        traits[0] = seed
            .gap
            .zip(sample.gap)
            .map(|(x, y)| similarity(x as f64, y as f64));
        traits[2] = measure(a).zip(measure(b)).map(|(x, y)| similarity(x, y));
    } else if id != Some(1.) {
        return None;
    }
    Some(Hit {
        sample,
        traits,
        score: 0.,
    })
}

fn rank(hits: &mut [Hit<'_>], seed: Sample<'_>, weights: [f64; 3]) {
    for hit in &mut *hits {
        // A quarter for family membership. Missing facets earn no support and
        // never count as a shared ID. The index is not a calibrated probability.
        let family = u8::from(seed.row.kind == hit.sample.row.kind) as f64;
        let evidence: f64 = hit
            .traits
            .iter()
            .zip(weights)
            .map(|(v, w)| v.unwrap_or(0.) * w)
            .sum();
        hit.score = 0.25 * family + 0.75 * evidence;
    }
    hits.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| b.sample.row.at_ms.cmp(&a.sample.row.at_ms))
            .then_with(|| a.sample.row.id.cmp(&b.sample.row.id))
    });
}

fn weights(
    hits: &[Hit<'_>],
    path: &Path,
    available: [bool; 3],
    seed: Option<Sample<'_>>,
) -> ([f64; 3], usize) {
    let mut logits = [0_f64; 3];
    if let Some(i) = path.priority {
        logits[i] = 8_f64.ln();
    }
    let mut feedback = 0;
    for hit in hits {
        if seed.map(|s| &s.row.id) != path.voted_seed.as_ref() {
            break;
        }
        if let Some(sign) = path.votes.get(&hit.sample.row.id) {
            for (i, value) in hit.traits.iter().enumerate() {
                if let Some(value) = value {
                    logits[i] += f64::from(*sign) * (value - 0.5) * 2.;
                }
            }
            feedback += 1;
        }
    }
    let mut result = [0.; 3];
    for i in 0..3 {
        if available[i] {
            result[i] = logits[i].clamp(-6., 6.).exp();
        }
    }
    let total: f64 = result.iter().sum();
    if total > 0. {
        result = result.map(|w| w / total);
    }
    (result, feedback)
}

impl<'a> Analysis<'a> {
    pub(super) fn group(&self, key: &str) -> Option<&Group<'a>> {
        self.groups
            .iter()
            .chain(&self.alternate)
            .find(|g| g.key == key)
    }

    // A match can lie outside the current band, or belong to a different
    // family through a shared ID. Resolve a real group before making it a seed.
    pub(super) fn destination(&self, hit: &Hit<'_>) -> Option<Destination> {
        self.locate(&hit.sample.row.id)
    }

    pub(super) fn locate(&self, id: &str) -> Option<Destination> {
        self.groups
            .get(self.active)
            .into_iter()
            .chain(&self.groups)
            .chain(&self.alternate)
            .find_map(|group| {
                let index = group.members.iter().position(|s| s.row.id == id)?;
                Some(Destination {
                    group: group.key.clone(),
                    id: id.to_owned(),
                    rare: group.members.len() < 3,
                    page: index / 3,
                })
            })
    }

    pub(super) fn missing_match(&self, inspected: Option<&str>) -> bool {
        inspected.is_some_and(|id| !self.matches.iter().any(|m| m.sample.row.id == id))
    }

    pub(super) fn selection(&self, inspected: Option<&String>) -> usize {
        self.matches
            .iter()
            .position(|m| Some(&m.sample.row.id) == inspected)
            .unwrap_or(0)
    }

    pub(super) fn links(&self, inspected: Option<&String>) -> impl Iterator<Item = &Hit<'a>> {
        let index = self.selection(inspected);
        let third = self.matches.get(index.max(2));
        self.matches.iter().take(2).chain(third)
    }

    pub(super) fn new(rows: &'a [Observation], path: &Path) -> Self {
        let samples = samples(rows);
        let (recurring, leads) = neighborhoods(&samples);
        let sparse = recurring.is_empty() && !leads.is_empty();
        let rare = path.rare.unwrap_or(sparse);
        let (groups, alternate) = if rare {
            (leads, recurring)
        } else {
            (recurring, leads)
        };
        let active = groups
            .iter()
            .position(|g| Some(&g.key) == path.group.as_ref())
            .unwrap_or(0);
        let group = groups.get(active);
        let reference = group.and_then(|g| g.members.first().copied());
        let pinned = group
            .filter(|g| Some(&g.key) == path.group.as_ref())
            .and_then(|g| {
                g.members
                    .iter()
                    .find(|s| Some(&s.row.id) == path.seed.as_ref())
                    .copied()
            });
        // A live window can evict a selection between frames. Never present a
        // different observation as the user's saved starting point.
        let missing_group =
            path.group.is_some() && group.is_none_or(|g| Some(&g.key) != path.group.as_ref());
        let expired = missing_group || (path.custom && path.seed.is_some() && pinned.is_none());
        let seed = if expired {
            None
        } else if path.custom {
            pinned.or(reference)
        } else {
            reference
        };
        let candidates = |anchor: Option<Sample<'a>>| {
            samples
                .iter()
                .filter_map(|&s| compare(anchor?, s))
                .collect::<Vec<_>>()
        };
        let mut automatic = candidates(reference.filter(|_| !expired));
        let mut matches = candidates(seed);
        let supported = |hits: &[Hit<'_>]| {
            std::array::from_fn(|i| hits.iter().any(|hit| hit.traits[i].is_some()))
        };
        let available = supported(&matches);
        let baseline = Path::default();
        let guidance = if path.custom { path } else { &baseline };
        let (weights, feedback) = weights(&matches, guidance, available, seed);
        if let (Some(original), Some(current)) = (reference, seed) {
            let (balanced, _) =
                self::weights(&automatic, &baseline, supported(&automatic), reference);
            rank(&mut automatic, original, balanced);
            if guidance.strict {
                matches.retain(|hit| hit.traits[1] == Some(1.));
            }
            rank(&mut matches, current, weights);
        }
        Self {
            count: samples.len(),
            samples,
            expired,
            rare,
            groups,
            alternate,
            active,
            seed,
            automatic,
            matches,
            weights,
            available,
            feedback,
        }
    }
}
