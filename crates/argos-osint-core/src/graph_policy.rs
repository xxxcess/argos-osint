//! Bounded CPU message-passing prototype for BBK and dataset exploration.
//!
//! Domain adapters supply permitted observations and eligible actions. This module
//! has no checkpoint loader or runtime policy registration. The benchmark uses fixture
//! weights and measures the numerical kernel independently of training and qualification.

use std::fmt;
use std::hint::black_box;
use std::mem;
use std::time::Instant;

use serde::Serialize;

pub const MAX_NODES: usize = 256;
pub const MAX_EDGES: usize = 1_024;
pub const MAX_ACTIONS: usize = 32;
pub const NODE_FEATURES: usize = 16;
pub const ACTION_FEATURES: usize = 8;
pub const WIDTH: usize = 64;
const RELATIONS: usize = 6;

pub type Embedding = [f32; WIDTH];

/// Relations carried by the observed graph. Each adapter assigns these from evidence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Relation {
    Adjacent,
    Contains,
    Recorded,
    Candidate,
    LastSeen,
    Supports,
}

const RELATION_KINDS: [Relation; RELATIONS] = [
    Relation::Adjacent,
    Relation::Contains,
    Relation::Recorded,
    Relation::Candidate,
    Relation::LastSeen,
    Relation::Supports,
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Edge {
    pub source: usize,
    pub target: usize,
    pub relation: Relation,
}

/// Nodes and directed edges in stable, adapter-defined order.
pub struct ObservedGraph<'a> {
    pub nodes: &'a [[f32; NODE_FEATURES]],
    pub edges: &'a [Edge],
}

/// Typed weighted mean of incoming messages followed by a shared node update.
pub struct MessageLayer {
    pub own: [Embedding; WIDTH],
    pub incoming: [Embedding; WIDTH],
    pub relation_scale: [Embedding; RELATIONS],
    pub bias: Embedding,
}

pub struct Encoder {
    pub input: [[f32; NODE_FEATURES]; WIDTH],
    pub layers: [MessageLayer; 2],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EncodeError {
    GraphBudget,
    ActionBudget,
    Index,
    NonFinite,
}

impl fmt::Display for EncodeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::GraphBudget => "observed graph exceeds the encoder budget",
            Self::ActionBudget => "action set exceeds the encoder budget",
            Self::Index => "graph or action references an unknown node",
            Self::NonFinite => "graph inference encountered a non-finite value",
        })
    }
}

impl std::error::Error for EncodeError {}

fn dot<const N: usize>(weights: &[f32; N], values: &[f32; N]) -> f32 {
    weights
        .iter()
        .zip(values)
        .map(|(weight, value)| weight * value)
        .sum()
}

fn activate(value: f32) -> Result<f32, EncodeError> {
    if !value.is_finite() {
        return Err(EncodeError::NonFinite);
    }
    Ok(value.max(0.0))
}

impl Encoder {
    /// Encode a finite graph containing at least one actor or context node.
    pub fn encode(&self, graph: &ObservedGraph<'_>) -> Result<Vec<Embedding>, EncodeError> {
        let count = graph.nodes.len();
        if count == 0 || count > MAX_NODES || graph.edges.len() > MAX_EDGES {
            return Err(EncodeError::GraphBudget);
        }
        let mut degree = vec![0_u16; count];
        for edge in graph.edges {
            if edge.source >= count || edge.target >= count {
                return Err(EncodeError::Index);
            }
            degree[edge.target] += 1;
        }

        let mut states = vec![[0.0; WIDTH]; count];
        for (node, state) in graph.nodes.iter().zip(&mut states) {
            for (row, value) in self.input.iter().zip(state) {
                *value = activate(dot(row, node))?;
            }
        }
        let mut incoming = vec![[0.0; WIDTH]; count];
        let mut next = vec![[0.0; WIDTH]; count];
        for layer in &self.layers {
            incoming.fill([0.0; WIDTH]);
            for edge in graph.edges {
                let scale = &layer.relation_scale[edge.relation as usize];
                let sender = &states[edge.source];
                for (feature, sum) in incoming[edge.target].iter_mut().enumerate() {
                    *sum += sender[feature] * scale[feature];
                }
            }
            for (node, messages) in incoming.iter_mut().enumerate() {
                let denominator = f32::from(degree[node].max(1));
                for message in messages.iter_mut() {
                    *message /= denominator;
                }
                for (feature, output) in next[node].iter_mut().enumerate() {
                    let value = dot(&layer.own[feature], &states[node])
                        + dot(&layer.incoming[feature], messages)
                        + layer.bias[feature];
                    *output = activate(value)?;
                }
            }
            mem::swap(&mut states, &mut next);
        }
        Ok(states)
    }
}

/// An action descriptor with a domain-defined eligibility mask.
pub struct Action {
    pub target: Option<usize>,
    pub features: [f32; ACTION_FEATURES],
    pub eligible: bool,
}

/// Domain-specific readout. BBK and exploration use distinct weights.
pub struct ActionHead {
    pub actor: Embedding,
    pub target: Embedding,
    pub interaction: Embedding,
    pub action: [f32; ACTION_FEATURES],
    pub bias: f32,
}

impl ActionHead {
    /// Score eligible candidates in order. Actions such as Stop use a zero target embedding.
    pub fn logits(
        &self,
        nodes: &[Embedding],
        actor: usize,
        candidates: &[Action],
    ) -> Result<Vec<Option<f32>>, EncodeError> {
        if candidates.len() > MAX_ACTIONS {
            return Err(EncodeError::ActionBudget);
        }
        let actor = nodes.get(actor).ok_or(EncodeError::Index)?;
        let base = self.bias + dot(&self.actor, actor);
        let zero = [0.0; WIDTH];
        candidates
            .iter()
            .map(|action| {
                if !action.eligible {
                    return Ok(None);
                }
                let target = match action.target {
                    Some(index) => nodes.get(index).ok_or(EncodeError::Index)?,
                    None => &zero,
                };
                let interaction: f32 = self
                    .interaction
                    .iter()
                    .zip(actor)
                    .zip(target)
                    .map(|((weight, actor), target)| weight * actor * target)
                    .sum();
                let logit = base
                    + dot(&self.target, target)
                    + dot(&self.action, &action.features)
                    + interaction;
                if !logit.is_finite() {
                    return Err(EncodeError::NonFinite);
                }
                Ok(Some(logit))
            })
            .collect()
    }
}

#[derive(Debug, Serialize)]
pub struct EncoderProfile {
    pub nodes: usize,
    pub edges: usize,
    pub candidates: usize,
    pub iterations: usize,
    pub encoder_and_head_bytes: usize,
    pub encoder_scratch_bytes: usize,
    pub median_us: u64,
    pub p95_us: u64,
}

/// Execute the capped encoder and one head using fixed synthetic inputs and weights.
pub fn profile_fixture() -> Result<EncoderProfile, EncodeError> {
    const ITERATIONS: usize = 100;
    let nodes = (0..MAX_NODES)
        .map(|index| std::array::from_fn(|feature| ((index + feature) % 11) as f32 / 11.0))
        .collect::<Vec<_>>();
    let edges = (0..MAX_EDGES)
        .map(|index| Edge {
            source: index % MAX_NODES,
            target: (index + index / MAX_NODES + 1) % MAX_NODES,
            relation: RELATION_KINDS[index % RELATIONS],
        })
        .collect::<Vec<_>>();
    let graph = ObservedGraph {
        nodes: &nodes,
        edges: &edges,
    };
    let candidates = (0..MAX_ACTIONS)
        .map(|target| Action {
            target: Some(target),
            features: [0.1; ACTION_FEATURES],
            eligible: target % 4 != 0,
        })
        .collect::<Vec<_>>();
    let encoder = Encoder {
        input: [[0.05; NODE_FEATURES]; WIDTH],
        layers: std::array::from_fn(|_| MessageLayer {
            own: [[0.01; WIDTH]; WIDTH],
            incoming: [[0.01; WIDTH]; WIDTH],
            relation_scale: [[0.75; WIDTH]; RELATIONS],
            bias: [-0.005; WIDTH],
        }),
    };
    let head = ActionHead {
        actor: [0.01; WIDTH],
        target: [0.02; WIDTH],
        interaction: [0.03; WIDTH],
        action: [0.1; ACTION_FEATURES],
        bias: 0.0,
    };
    let run = || {
        let nodes = black_box(&encoder).encode(black_box(&graph))?;
        head.logits(&nodes, 0, &candidates)
    };
    for _ in 0..8 {
        black_box(run()?);
    }
    let mut durations = [0; ITERATIONS];
    for duration in &mut durations {
        let start = Instant::now();
        black_box(run()?);
        *duration = u64::try_from(start.elapsed().as_micros()).unwrap_or(u64::MAX);
    }
    durations.sort_unstable();
    Ok(EncoderProfile {
        nodes: nodes.len(),
        edges: edges.len(),
        candidates: candidates.len(),
        iterations: ITERATIONS,
        encoder_and_head_bytes: mem::size_of::<Encoder>() + mem::size_of::<ActionHead>(),
        encoder_scratch_bytes: nodes.len()
            * (3 * mem::size_of::<Embedding>() + mem::size_of::<u16>()),
        median_us: durations[ITERATIONS / 2 - 1],
        p95_us: durations[ITERATIONS * 95 / 100 - 1],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference_encoder() -> Encoder {
        let mut encoder = Encoder {
            input: [[0.0; NODE_FEATURES]; WIDTH],
            layers: std::array::from_fn(|_| MessageLayer {
                own: [[0.0; WIDTH]; WIDTH],
                incoming: [[0.0; WIDTH]; WIDTH],
                relation_scale: [[1.0; WIDTH]; RELATIONS],
                bias: [0.0; WIDTH],
            }),
        };
        encoder.input[0][0] = 1.0;
        for layer in &mut encoder.layers {
            layer.own[0][0] = 1.0;
            layer.incoming[0][0] = 1.0;
            layer.relation_scale[Relation::Recorded as usize][0] = 2.0;
        }
        encoder
    }

    #[test]
    fn typed_messages_match_a_two_hop_reference() {
        let mut nodes = [[0.0; NODE_FEATURES]; 4];
        nodes[0][0] = 1.0;
        let edges = [
            Edge {
                source: 0,
                target: 1,
                relation: Relation::Recorded,
            },
            Edge {
                source: 1,
                target: 2,
                relation: Relation::Recorded,
            },
            Edge {
                source: 0,
                target: 3,
                relation: Relation::LastSeen,
            },
            Edge {
                source: 2,
                target: 3,
                relation: Relation::Supports,
            },
        ];
        let encoded = reference_encoder()
            .encode(&ObservedGraph {
                nodes: &nodes,
                edges: &edges,
            })
            .unwrap();
        assert_eq!(
            encoded.iter().map(|node| node[0]).collect::<Vec<_>>(),
            vec![1.0, 4.0, 4.0, 1.0]
        );
        assert!(encoded
            .iter()
            .all(|node| node[1..].iter().all(|value| *value == 0.0)));
    }

    #[test]
    fn malformed_or_oversized_observations_are_rejected() {
        let encoder = reference_encoder();
        let nodes = [[0.0; NODE_FEATURES]; MAX_NODES + 1];
        assert_eq!(
            encoder.encode(&ObservedGraph {
                nodes: &nodes,
                edges: &[]
            }),
            Err(EncodeError::GraphBudget)
        );
        let edges = [Edge {
            source: 0,
            target: 1,
            relation: Relation::Adjacent,
        }];
        assert_eq!(
            encoder.encode(&ObservedGraph {
                nodes: &nodes[..1],
                edges: &edges
            }),
            Err(EncodeError::Index)
        );
        let nodes = [[f32::NAN; NODE_FEATURES]];
        assert_eq!(
            encoder.encode(&ObservedGraph {
                nodes: &nodes,
                edges: &[]
            }),
            Err(EncodeError::NonFinite)
        );
    }

    #[test]
    fn head_preserves_legal_mask_and_candidate_order() {
        let head = ActionHead {
            actor: [1.0; WIDTH],
            target: [1.0; WIDTH],
            interaction: [1.0; WIDTH],
            action: [1.0; ACTION_FEATURES],
            bias: 0.0,
        };
        let mut nodes = [[0.0; WIDTH]; 2];
        nodes[0][0] = 2.0;
        nodes[1][0] = 3.0;
        let candidates = [
            Action {
                target: Some(1),
                features: [0.0; ACTION_FEATURES],
                eligible: true,
            },
            Action {
                target: None,
                features: [100.0; ACTION_FEATURES],
                eligible: false,
            },
            Action {
                target: None,
                features: [0.0; ACTION_FEATURES],
                eligible: true,
            },
        ];
        assert_eq!(
            head.logits(&nodes, 0, &candidates).unwrap(),
            vec![Some(11.0), None, Some(2.0)]
        );
    }
}
