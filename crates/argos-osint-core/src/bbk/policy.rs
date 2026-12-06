//! Versioned BBK policy weights and CPU inference. Training tools stay outside the companion.

use std::fmt;

use sha2::Digest;
use sha2::Sha256;

use super::autopilot::PLANNER_VERSION;

pub use super::features::FEATURE_SCHEMA_VERSION;

/// Number of normalized inputs per candidate route.
pub const INPUTS: usize = 256;
/// Width of the first ReLU layer.
pub const HIDDEN_1: usize = 128;
/// Width of the second ReLU layer.
pub const HIDDEN_2: usize = 64;
/// Number of FP32 weights and biases in the default model.
pub const PARAMETERS: usize = INPUTS * HIDDEN_1 + HIDDEN_1 * HIDDEN_2 + HIDDEN_1 + 2 * HIDDEN_2 + 1;
/// Version of the binary weight layout and inference architecture.
pub const MODEL_FORMAT_VERSION: u16 = 1;
/// Ruleset the current model format qualifies against.
pub const POLICY_RULESET_VERSION: u16 = 3;

const MAGIC: [u8; 8] = *b"BBKPOL01";
const DIMENSIONS: [u16; 7] = [
    MODEL_FORMAT_VERSION,
    POLICY_RULESET_VERSION,
    FEATURE_SCHEMA_VERSION,
    PLANNER_VERSION,
    INPUTS as u16,
    HIDDEN_1 as u16,
    HIDDEN_2 as u16,
];
const HEADER_BYTES: usize = MAGIC.len() + DIMENSIONS.len() * size_of::<u16>();
const CHECKSUM_BYTES: usize = 32;
const PAYLOAD_BYTES: usize = HEADER_BYTES + PARAMETERS * size_of::<f32>();
/// Exact encoded file size, including the integrity digest.
pub const MODEL_BYTES: usize = PAYLOAD_BYTES + CHECKSUM_BYTES;
// Bound arithmetic even for a finite but damaged weight file.
const MAX_ABS_PARAMETER: f32 = 64.0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ModelError {
    /// The file or weights failed an integrity check.
    Corrupt,
    /// The weight layout, ruleset, feature schema or planner version differs.
    Incompatible,
}

impl fmt::Display for ModelError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Corrupt => formatter.write_str("BBK policy weights are corrupt"),
            Self::Incompatible => formatter.write_str("BBK policy version is incompatible"),
        }
    }
}

impl std::error::Error for ModelError {}

/// Immutable FP32 MLP shared by all BBK sessions. The output is a ranking score.
#[derive(Clone, Debug)]
pub struct Policy {
    parameters: Box<[f32]>,
    checksum: String,
}

impl Policy {
    /// Construct a model from dense row-major layers, with biases after each layer's
    /// weights. This order is shared by the offline trainer and binary encoder.
    pub fn from_parameters(parameters: &[f32]) -> Result<Self, ModelError> {
        Self::validate_parameters(parameters)?;
        let payload = Self::payload(parameters);
        let checksum = format!("{:x}", Sha256::digest(payload));
        Ok(Self {
            parameters: parameters.into(),
            checksum,
        })
    }

    /// Decode an exact-size, little-endian model with a content integrity digest.
    pub fn from_bytes(data: &[u8]) -> Result<Self, ModelError> {
        if data.len() < HEADER_BYTES || !data.starts_with(&MAGIC) {
            return Err(ModelError::Corrupt);
        }
        if data[..HEADER_BYTES] != Self::header() {
            return Err(ModelError::Incompatible);
        }
        if data.len() != MODEL_BYTES {
            return Err(ModelError::Corrupt);
        }
        let (payload, expected_digest) = data.split_at(PAYLOAD_BYTES);
        let digest = Sha256::digest(payload);
        if digest[..] != *expected_digest {
            return Err(ModelError::Corrupt);
        }
        let parameters: Box<[f32]> = payload[HEADER_BYTES..]
            .chunks_exact(size_of::<f32>())
            .map(|chunk| f32::from_le_bytes(chunk.try_into().expect("four-byte float")))
            .collect();
        Self::validate_parameters(&parameters)?;
        Ok(Self {
            parameters,
            checksum: format!("{digest:x}"),
        })
    }

    /// Encode the model for loading by the embedded BBK service.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut data = Self::payload(&self.parameters);
        let digest = Sha256::digest(&data);
        data.extend(digest);
        data
    }

    /// Parameters in the training and serialisation order.
    #[must_use]
    pub fn parameters(&self) -> &[f32] {
        &self.parameters
    }

    /// SHA-256 digest of the version header and FP32 parameters.
    #[must_use]
    pub fn checksum(&self) -> &str {
        &self.checksum
    }

    /// Encoded architecture and weight format version.
    #[must_use]
    pub const fn version(&self) -> u16 {
        MODEL_FORMAT_VERSION
    }

    /// Compatibility check for a session's game mechanics.
    #[must_use]
    pub const fn supports(&self, ruleset: u16) -> bool {
        ruleset == POLICY_RULESET_VERSION
    }

    /// Evaluate a permitted board and route feature vector.
    #[must_use]
    pub fn score(&self, features: &[f32; INPUTS]) -> f32 {
        let (first, rest) = self.parameters.split_at(INPUTS * HIDDEN_1 + HIDDEN_1);
        let (second, output) = rest.split_at(HIDDEN_1 * HIDDEN_2 + HIDDEN_2);
        let first = relu_layer::<INPUTS, HIDDEN_1>(first, features);
        let second = relu_layer::<HIDDEN_1, HIDDEN_2>(second, &first);
        dot(&output[..HIDDEN_2], &second) + output[HIDDEN_2]
    }

    fn validate_parameters(parameters: &[f32]) -> Result<(), ModelError> {
        if parameters.len() != PARAMETERS
            || parameters
                .iter()
                .any(|value| !value.is_finite() || value.abs() > MAX_ABS_PARAMETER)
        {
            return Err(ModelError::Corrupt);
        }
        Ok(())
    }

    fn header() -> [u8; HEADER_BYTES] {
        let mut header = [0; HEADER_BYTES];
        header[..MAGIC.len()].copy_from_slice(&MAGIC);
        for (chunk, field) in header[MAGIC.len()..].chunks_exact_mut(2).zip(DIMENSIONS) {
            chunk.copy_from_slice(&field.to_le_bytes());
        }
        header
    }

    fn payload(parameters: &[f32]) -> Vec<u8> {
        let mut data = Vec::with_capacity(MODEL_BYTES);
        data.extend(Self::header());
        for &value in parameters {
            data.extend(value.to_le_bytes());
        }
        data
    }
}

fn relu_layer<const IN: usize, const OUT: usize>(
    parameters: &[f32],
    input: &[f32; IN],
) -> [f32; OUT] {
    let (weights, biases) = parameters.split_at(IN * OUT);
    std::array::from_fn(|row| {
        (dot(&weights[row * IN..(row + 1) * IN], input) + biases[row]).max(0.0)
    })
}

fn dot(weights: &[f32], inputs: &[f32]) -> f32 {
    weights.iter().zip(inputs).map(|(w, x)| w * x).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_model_round_trips_with_the_trainer_layer_order() {
        assert_eq!(PARAMETERS, 41_217);
        let mut parameters = vec![0.0; PARAMETERS];
        parameters[0] = 2.0;
        parameters[INPUTS * HIDDEN_1] = -1.0;
        parameters[INPUTS * HIDDEN_1 + HIDDEN_1] = 3.0;
        parameters[PARAMETERS - HIDDEN_2 - 1] = 4.0;
        parameters[PARAMETERS - 1] = 5.0;
        let model = Policy::from_parameters(&parameters).unwrap();
        let loaded = Policy::from_bytes(&model.to_bytes()).unwrap();
        let mut input = [0.0; INPUTS];
        input[0] = 1.0;
        assert_eq!(loaded.score(&input), 17.0, "sparse positive path");
        input[0] = 0.0;
        assert_eq!(loaded.score(&input), 5.0, "negative first layer is clipped");
        assert_eq!(
            model.checksum(),
            loaded.checksum(),
            "stable exported identity"
        );
    }

    #[test]
    fn loader_rejects_corruption_and_incompatible_versions() {
        let model = Policy::from_parameters(&vec![0.0; PARAMETERS]).unwrap();
        let mut data = model.to_bytes();
        data[HEADER_BYTES] ^= 1;
        assert_eq!(Policy::from_bytes(&data).unwrap_err(), ModelError::Corrupt);
        let mut data = model.to_bytes();
        data[MAGIC.len()] ^= 1;
        assert_eq!(
            Policy::from_bytes(&data).unwrap_err(),
            ModelError::Incompatible
        );
        let mut parameters = vec![0.0; PARAMETERS];
        parameters[0] = f32::NAN;
        assert_eq!(
            Policy::from_parameters(&parameters).unwrap_err(),
            ModelError::Corrupt
        );
    }
}
