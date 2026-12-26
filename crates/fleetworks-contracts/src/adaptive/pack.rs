//! Shadow packs have no authority over verification, warning or publication.
//! Both byte identities are pinned by the build, never by a sidecar file.
use std::fs;
use std::io::Read;
use std::path::Path;
use std::sync::LazyLock;

use serde::Deserialize;
use sha2::Digest;
use sha2::Sha256;

use super::Domain;

const FEATURES: [&str; 8] = [
    "support",
    "missing",
    "contrast",
    "history",
    "cost",
    "relationship",
    "temporal",
    "coverage",
];
pub(super) const OUTPUTS: [&str; 7] = [
    "rank",
    "stop",
    "wait",
    "atlas",
    "pulse",
    "frontier",
    "synthesis",
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Artifact {
    path: String,
    size: usize,
    sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Component {
    domain: Domain,
    qualified: bool,
    fallback: String,
    abi_sha256: String,
    model: Artifact,
    vectors: Artifact,
    report: Artifact,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: u8,
    source: String,
    run: String,
    qualified: bool,
    components: [Component; 2],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rank {
    weights: [f32; 8],
    bias: f32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Model {
    per_work: bool,
    margin: f32,
    rank: Option<Rank>,
    schema: u8,
    domain: Domain,
    features: [String; 8],
    outputs: [String; 7],
    w1: [[f32; 8]; 16],
    b1: [f32; 16],
    w2: [[f32; 16]; 7],
    b2: [f32; 7],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Vector {
    inputs: [f32; 8],
    outputs: [f32; 7],
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn read(path: &Path, expected: &str) -> Option<Vec<u8>> {
    const LIMIT: u64 = 2 * 1024 * 1024;
    let metadata = path.symlink_metadata().ok()?;
    if !metadata.is_file() || metadata.len() > LIMIT {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= LIMIT && digest(&bytes) == expected).then_some(bytes)
}

impl Artifact {
    fn parse<T: serde::de::DeserializeOwned>(&self, root: &Path, path: &str) -> Option<T> {
        if self.path != path {
            return None;
        }
        let bytes = read(&root.join(path), &self.sha256)?;
        if bytes.len() != self.size {
            return None;
        }
        serde_json::from_slice(&bytes).ok()
    }
}

impl Model {
    fn logits(&self, x: [f32; 8]) -> Option<[f32; 7]> {
        if !x.iter().all(|v| (0.0..=1.0).contains(v)) {
            return None;
        }
        let mut hidden = self.b1;
        for (value, row) in hidden.iter_mut().zip(self.w1.iter()) {
            *value += row.iter().zip(x).map(|(w, v)| w * v).sum::<f32>();
            if !value.is_finite() {
                return None;
            }
            *value = value.max(0.0);
        }
        let mut outputs = self.b2;
        for (value, row) in outputs.iter_mut().zip(self.w2.iter()) {
            *value += row.iter().zip(hidden).map(|(w, v)| w * v).sum::<f32>();
        }
        if let Some(rank) = &self.rank {
            outputs[0] = rank.bias + rank.weights.iter().zip(x).map(|(w, v)| w * v).sum::<f32>();
        }
        outputs.iter().all(|v| v.is_finite()).then_some(outputs)
    }
}

struct Pack {
    manifest: Manifest,
    models: [Model; 2],
}

impl Pack {
    fn load(root: &Path, source: &str, lock: &str) -> Option<Self> {
        if !root.is_absolute()
            || root.canonicalize().ok()? != root
            || source.len() != 40
            || !source.bytes().all(|c| c.is_ascii_hexdigit())
        {
            return None;
        }
        let manifest: Manifest =
            serde_json::from_slice(&read(&root.join("manifest.json"), lock)?).ok()?;
        if manifest.schema != 1
            || manifest.source != source
            || manifest.run.is_empty()
            || manifest.qualified
        {
            return None;
        }
        let abi = format!(
            r#"{{"features":{},"outputs":{},"schema":1}}"#,
            serde_json::to_string(&FEATURES).ok()?,
            serde_json::to_string(&OUTPUTS).ok()?
        );
        let mut models = Vec::new();
        for (component, (domain, folder)) in manifest.components.iter().zip([
            (Domain::Workstation, "workstation"),
            (Domain::Vigil, "vigil"),
        ]) {
            if component.domain != domain
                || component.qualified
                || component.fallback != "deterministic"
                || component.abi_sha256 != digest(abi.as_bytes())
                || !root.join(folder).symlink_metadata().ok()?.is_dir()
            {
                return None;
            }
            let report: serde_json::Value = component
                .report
                .parse(root, &format!("{folder}/report.json"))?;
            if report["domain"] != folder
                || report["qualified"] != false
                || report["license"] != "Apache-2.0"
                || report["architecture"] != "8-16-ReLU-7/f32"
            {
                return None;
            }
            let model: Model = component
                .model
                .parse(root, &format!("{folder}/model.json"))?;
            if model.schema != 1
                || (model.per_work && model.rank.is_none())
                || !matches!(model.margin, -1. | 0. | 0.5 | 1. | 2. | 3. | 4. | 6. | 8.)
                || report["stopping_guard"]["margin"].as_f64()? != f64::from(model.margin)
                || report["ranking"]["selected"]
                    != if model.per_work {
                        "per_work"
                    } else if model.rank.is_some() {
                        "independent"
                    } else {
                        "shared"
                    }
                || model.domain != domain
                || model.features != FEATURES
                || model.outputs != OUTPUTS
            {
                return None;
            }
            let vectors: Vec<Vector> = component
                .vectors
                .parse(root, &format!("{folder}/vectors.json"))?;
            if !(10..=128).contains(&vectors.len()) {
                return None;
            }
            for case in vectors {
                let actual = model.logits(case.inputs)?;
                if actual
                    .iter()
                    .zip(case.outputs)
                    .any(|(a, b)| !b.is_finite() || (a - b).abs() > 1e-5 * (1.0 + b.abs()))
                {
                    return None;
                }
            }
            models.push(model);
        }
        Some(Self {
            manifest,
            models: models.try_into().ok()?,
        })
    }
}

static PACK: LazyLock<Option<Pack>> = LazyLock::new(|| {
    let source = option_env!("FLEETWORKS_ADAPTIVE_SOURCE")?;
    let lock = option_env!("FLEETWORKS_ADAPTIVE_SHA256")?;
    let root = std::env::current_exe().ok()?.parent()?.join("adaptive");
    Pack::load(&root, source, lock)
});

#[must_use]
pub fn shadow_available() -> bool {
    PACK.is_some()
}

/// Loading and reference-vector checks are distinct from a user inference.
#[must_use]
pub fn shadow_inventory() -> String {
    if let Some(pack) = PACK.as_ref() {
        return format!("Experimental shadow verified · source {} · Workstation {} · Vigil {}. Enable per review in Frontier. Scores never change checks or warnings.",
            pack.manifest.source,pack.manifest.components[0].model.sha256,pack.manifest.components[1].model.sha256);
    }
    if option_env!("FLEETWORKS_ADAPTIVE_SOURCE").is_some()
        || option_env!("FLEETWORKS_ADAPTIVE_SHA256").is_some()
    {
        "Shadow pack missing or rejected. Frontier uses deterministic ranking.".into()
    } else {
        "No shadow pack bundled. Frontier uses deterministic ranking.".into()
    }
}

fn priority(rank: f32, cost: f32, per_work: bool) -> Option<f32> {
    if !per_work {
        return Some(rank);
    }
    if !matches!(cost, 0.25 | 0.5 | 0.75 | 1.) {
        return None;
    }
    Some(1. / (1. + (-rank).clamp(-80., 80.).exp()) / (4. * cost))
}

pub(super) fn score(
    domain: Domain,
    inputs: [f32; 8],
) -> Option<([f32; 7], f32, f32, &'static str)> {
    let pack = PACK.as_ref()?;
    let i = match domain {
        Domain::Workstation => 0,
        Domain::Vigil => 1,
    };
    let logits = pack.models[i].logits(inputs)?;
    Some((
        logits,
        priority(logits[0], inputs[4], pack.models[i].per_work)?,
        pack.models[i].margin,
        &pack.manifest.components[i].model.sha256,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cost_adjustment_preserves_raw_stopping_scores() {
        assert_eq!(priority(-1., 0., false), Some(-1.));
        assert_eq!(priority(1., 0., true), None);
        assert_eq!(priority(0., 0.5, true), Some(0.25));
        assert!(priority(0., 0.25, true) > priority(1., 0.5, true));
    }

    #[test]
    fn rejects_invalid_activations() {
        let model = Model {
            per_work: false,
            margin: -1.,
            rank: None,
            schema: 1,
            domain: Domain::Workstation,
            features: FEATURES.map(String::from),
            outputs: OUTPUTS.map(String::from),
            w1: [[1.; 8]; 16],
            b1: [-1.; 16],
            w2: [[1.; 16]; 7],
            b2: [1.; 7],
        };
        assert_eq!(model.logits([0.; 8]), Some([1.; 7]));
        assert_eq!(model.logits([1.; 8]), Some([113.; 7]));
        assert!(model.logits([f32::NAN; 8]).is_none());
        assert!(model.logits([1.1; 8]).is_none());
    }

    #[test]
    #[ignore = "requires a freshly trained composite from the adaptive lane"]
    fn trained_composite() {
        let dir = std::env::var("ADAPTIVE_TEST_PACK").unwrap();
        let source = std::env::var("ADAPTIVE_TEST_SOURCE").unwrap();
        let digest = std::env::var("ADAPTIVE_TEST_SHA256").unwrap();
        let root = Path::new(&dir);
        assert!(Pack::load(root, &source, &digest).is_some());
        assert!(Pack::load(root, &"0".repeat(40), &digest).is_none());
        assert!(Pack::load(root, &source, &"0".repeat(64)).is_none());
    }
}
