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
use serde::Serialize;

use crate::bbk::neural_input;
use crate::bbk::neural_input::NeuralReply;
use crate::bbk::neural_input::NeuralRequest;
use crate::bbk::observed_policy::PrimitiveCandidate;
use crate::bbk::perspective::UnitObservation;

const MAX_REPLY_BYTES: u64 = 256;

pub(crate) enum WorkerMode {
    Greedy,
    GreedyResetGru,
    Sample(u64),
}

#[derive(Clone, Copy, Debug, Serialize, ValueEnum)]
pub(crate) enum Variant {
    #[value(name = "cnn-gnn")]
    #[serde(rename = "cnn-gnn")]
    Graph,
    #[value(name = "cnn-gnn-gru")]
    #[serde(rename = "cnn-gnn-gru")]
    Gru,
    #[value(name = "cnn-gnn-tcn")]
    #[serde(rename = "cnn-gnn-tcn")]
    Tcn,
    #[value(name = "cnn-gnn-gru-tcn")]
    #[serde(rename = "cnn-gnn-gru-tcn")]
    Fused,
}

#[derive(Serialize)]
struct TeacherDecision<'a> {
    #[serde(flatten)]
    request: NeuralRequest<'a>,
    teacher: usize,
}

/// Export one labeled choice. The planner selects the first effective candidate.
pub(crate) fn write_training(
    writer: &mut dyn Write,
    game: u32,
    observation: &UnitObservation,
    candidates: &[PrimitiveCandidate],
    forced: bool,
) -> Result<()> {
    let (request, order) = neural_input::request(game, observation, candidates, forced)?;
    let teacher = order
        .iter()
        .position(|&index| index == 0)
        .context("no legal action")?;
    write_message(writer, &TeacherDecision { request, teacher })
}

pub(crate) fn write_message(writer: &mut dyn Write, request: &impl Serialize) -> Result<()> {
    serde_json::to_writer(&mut *writer, request)?;
    writer.write_all(b"\n")?;
    Ok(())
}

#[derive(Serialize)]
struct RolloutDecision<'a> {
    #[serde(flatten)]
    request: NeuralRequest<'a>,
    selected: usize,
    log_probability: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    critic_state: Option<[f32; 16]>,
}

pub(crate) struct RolloutLog<'a> {
    pub(crate) output: &'a mut dyn Write,
    pub(crate) critic_state: Option<[f32; 16]>,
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
        mode: WorkerMode,
    ) -> Result<Self> {
        let value = variant
            .to_possible_value()
            .context("unsupported BBK worker variant")?;
        let name = value.get_name();
        let mut command = std::process::Command::new(python);
        command
            .arg(script)
            .arg("serve")
            .arg("--checkpoint")
            .arg(checkpoint)
            .arg("--variant")
            .arg(name);
        match mode {
            WorkerMode::Greedy => {}
            WorkerMode::GreedyResetGru => {
                command.arg("--reset-gru");
            }
            WorkerMode::Sample(seed) => {
                command.arg("--sample-seed").arg(seed.to_string());
            }
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .with_context(|| format!("start {name} worker at {}", script.display()))?;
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
        rollout: Option<RolloutLog<'_>>,
    ) -> Result<usize> {
        let start = Instant::now();
        let (request, order) = neural_input::request(game, observation, candidates, forced)?;
        let input = self.input.as_mut().context("worker input has closed")?;
        write_message(input, &request)?;
        input.flush()?;

        let mut buffer = Vec::new();
        self.output
            .by_ref()
            .take(MAX_REPLY_BYTES)
            .read_until(b'\n', &mut buffer)?;
        ensure!(buffer.ends_with(b"\n"), "worker reply absent or too long");
        let reply: NeuralReply =
            serde_json::from_slice(&buffer).context("invalid BBK worker reply")?;
        let selected = if rollout.is_some() {
            reply.original_index(&order)?
        } else {
            reply.greedy_index(&order)?
        };
        self.elapsed_us
            .push(start.elapsed().as_micros().min(u128::from(u64::MAX)) as u64);
        if let Some(rollout) = rollout {
            let log_probability = reply.sampled_log_probability()?;
            write_message(
                rollout.output,
                &RolloutDecision {
                    request,
                    selected: reply.selected(),
                    log_probability,
                    critic_state: rollout.critic_state,
                },
            )?;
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
