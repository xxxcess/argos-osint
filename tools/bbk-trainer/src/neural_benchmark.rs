//! Observation-only data and process protocol for the offline neural ablation.

use std::io::BufRead;
use std::io::BufReader;
use std::io::BufWriter;
use std::io::Read as _;
use std::io::Write;
use std::path::Path;
use std::process::Child;
use std::process::ChildStdin;
use std::process::ChildStdout;
use std::process::Stdio;
use std::time::Instant;

use anyhow::ensure;
use anyhow::Context as _;
use anyhow::Result;
use clap::ValueEnum;
use fleetworks_contracts::bbk::ActionKind;
use fleetworks_contracts::bbk::Cell;
use fleetworks_contracts::bbk::Command;
use fleetworks_contracts::bbk::Ruleset;
use serde::Deserialize;
use serde::Serialize;

use crate::bbk::observed_policy;
use crate::bbk::observed_policy::PrimitiveCandidate;
use crate::bbk::perspective::UnitObservation;

const MAX_REPLY_BYTES: u64 = 256;

#[derive(Clone, Copy, Debug, Serialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Variant {
    CnnGnn,
    CnnGnnGru,
    CnnGnnTcn,
    CnnGnnGruTcn,
}

impl Variant {
    fn name(self) -> &'static str {
        match self {
            Self::CnnGnn => "cnn-gnn",
            Self::CnnGnnGru => "cnn-gnn-gru",
            Self::CnnGnnTcn => "cnn-gnn-tcn",
            Self::CnnGnnGruTcn => "cnn-gnn-gru-tcn",
        }
    }
}

#[derive(Serialize)]
struct Decision<'a> {
    event: &'static str,
    game: u32,
    observation: &'a UnitObservation,
    actions: Vec<Action<'a>>,
    actor_route_steps: Option<u16>,
    #[serde(skip_serializing_if = "is_false")]
    forced: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    teacher: Option<usize>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Serialize)]
struct Action<'a> {
    kind: ActionKind,
    cell: ActionCell,
    target: Option<&'a str>,
    ap_cost: u8,
    route_steps: Option<u16>,
}

#[derive(Serialize)]
struct ActionCell {
    x: u8,
    y: u8,
}

fn decision<'a>(
    game: u32,
    observation: &'a UnitObservation,
    candidates: &'a [PrimitiveCandidate],
    forced: bool,
) -> Result<(Decision<'a>, Vec<usize>)> {
    let rules = Ruleset::for_version(observation.ruleset).context("unknown BBK ruleset")?;
    let actor = &observation.unit;
    let size = usize::from(rules.board_size);
    let routes = observed_policy::route_distances(observation).context("no BBK route map")?;
    let route_steps = |cell: Cell| {
        routes
            .get(usize::from(cell.y) * size + usize::from(cell.x))
            .copied()
            .filter(|&steps| steps != u16::MAX)
    };

    // Remove the planner's ranking while preserving one-to-one engine indices.
    let mut order: Vec<usize> = (0..candidates.len()).collect();
    order.sort_by_cached_key(|&index| candidates[index].command.canonical());
    let mut actions = Vec::with_capacity(order.len());
    for &index in &order {
        let command = &candidates[index].command;
        let (cell, target) = match command {
            Command::Move { to } => (*to, None),
            Command::PlantBomb { cell } | Command::ThrowBomb { cell } => (*cell, None),
            Command::Attack { target } => {
                let unit = observation
                    .units
                    .iter()
                    .find(|unit| unit.alive && unit.id == *target)
                    .context("attack target is absent from the unit observation")?;
                (unit.cell, Some(target.as_str()))
            }
            Command::FieldOn | Command::FieldOff | Command::EndTurn => (actor.cell, None),
        };
        let kind = command.kind();
        let ap_cost = match command {
            Command::Move { .. } if actor.free_steps > 0 => 0,
            _ => rules.action_cost(kind).unwrap_or_default(),
        };
        actions.push(Action {
            kind,
            cell: ActionCell {
                x: cell.x,
                y: cell.y,
            },
            target,
            ap_cost,
            route_steps: route_steps(cell),
        });
    }
    let request = Decision {
        event: "decision",
        game,
        observation,
        actions,
        actor_route_steps: route_steps(actor.cell),
        forced,
        teacher: None,
    };
    Ok((request, order))
}

/// Export one labeled choice. The planner selects the first effective candidate.
pub(crate) fn write_training(
    writer: &mut dyn Write,
    game: u32,
    observation: &UnitObservation,
    candidates: &[PrimitiveCandidate],
    forced: bool,
) -> Result<()> {
    let (mut request, order) = decision(game, observation, candidates, forced)?;
    request.teacher = Some(
        order
            .iter()
            .position(|&index| index == 0)
            .context("no legal action")?,
    );
    write_message(writer, &request)
}

pub(crate) fn write_message(writer: &mut dyn Write, request: &impl Serialize) -> Result<()> {
    serde_json::to_writer(&mut *writer, request)?;
    writer.write_all(b"\n")?;
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    selected: usize,
    log_probability: Option<f64>,
}

#[derive(Serialize)]
struct RolloutDecision<'a> {
    #[serde(flatten)]
    request: Decision<'a>,
    selected: usize,
    log_probability: f64,
}

#[derive(Serialize)]
pub(crate) struct InferenceStats {
    decisions: usize,
    p50_round_trip_us: u64,
    p95_round_trip_us: u64,
}

/// One persistent CPU worker for all paired games of a single model variant.
pub(crate) struct Worker {
    child: Child,
    input: Option<BufWriter<ChildStdin>>,
    output: BufReader<ChildStdout>,
    elapsed_us: Vec<u64>,
}

impl Worker {
    pub(crate) fn spawn(
        python: &Path,
        script: &Path,
        checkpoint: &Path,
        variant: Variant,
        sample_seed: Option<u64>,
    ) -> Result<Self> {
        let mut command = std::process::Command::new(python);
        command
            .arg(script)
            .arg("serve")
            .arg("--checkpoint")
            .arg(checkpoint)
            .arg("--variant")
            .arg(variant.name());
        if let Some(seed) = sample_seed {
            command.arg("--sample-seed").arg(seed.to_string());
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .with_context(|| format!("start {} worker at {}", variant.name(), script.display()))?;
        let input = BufWriter::new(child.stdin.take().expect("worker stdin was piped"));
        let output = BufReader::new(child.stdout.take().expect("worker stdout was piped"));
        Ok(Self {
            child,
            input: Some(input),
            output,
            elapsed_us: Vec::new(),
        })
    }

    pub(crate) fn choose(
        &mut self,
        game: u32,
        observation: &UnitObservation,
        candidates: &[PrimitiveCandidate],
        forced: bool,
        rollout: Option<&mut dyn Write>,
    ) -> Result<usize> {
        let start = Instant::now();
        let (request, order) = decision(game, observation, candidates, forced)?;
        let input = self.input.as_mut().context("worker input has closed")?;
        write_message(input, &request)?;
        input.flush()?;

        let mut buffer = Vec::new();
        self.output
            .by_ref()
            .take(MAX_REPLY_BYTES)
            .read_until(b'\n', &mut buffer)?;
        ensure!(buffer.ends_with(b"\n"), "worker reply absent or too long");
        let reply: Reply = serde_json::from_slice(&buffer).context("invalid BBK worker reply")?;
        let selected = *order
            .get(reply.selected)
            .context("worker chose an illegal index")?;
        self.elapsed_us
            .push(start.elapsed().as_micros().min(u128::from(u64::MAX)) as u64);
        if let Some(output) = rollout {
            let log_probability = reply
                .log_probability
                .filter(|value| value.is_finite() && *value <= 1e-7)
                .context("worker omitted a valid sampled-action log probability")?;
            write_message(
                output,
                &RolloutDecision {
                    request,
                    selected: reply.selected,
                    log_probability,
                },
            )?;
        } else {
            ensure!(
                reply.log_probability.is_none(),
                "greedy worker returned a sampled-action log probability"
            );
        }
        Ok(selected)
    }

    pub(crate) fn finish(mut self) -> Result<InferenceStats> {
        drop(self.input.take());
        let status = self.child.wait().context("wait for the BBK worker")?;
        ensure!(status.success(), "BBK worker exited with {status}");
        self.elapsed_us.sort_unstable();
        let decisions = self.elapsed_us.len();
        let at = |percent: usize| {
            let rank = (decisions * percent).div_ceil(100).saturating_sub(1);
            self.elapsed_us.get(rank).copied().unwrap_or_default()
        };
        Ok(InferenceStats {
            decisions,
            p50_round_trip_us: at(50),
            p95_round_trip_us: at(95),
        })
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
