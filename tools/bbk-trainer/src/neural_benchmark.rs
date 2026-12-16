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

struct WorkerChoice<'a> {
    request: NeuralRequest<'a>,
    reply: NeuralReply,
    selected: usize,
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
    ) -> Result<usize> {
        self.decide(
            game,
            observation,
            candidates,
            forced,
            NeuralReply::greedy_index,
        )
        .map(|choice| choice.selected)
    }

    pub(crate) fn choose_for_rollout(
        &mut self,
        game: u32,
        observation: &UnitObservation,
        candidates: &[PrimitiveCandidate],
        forced: bool,
        rollout: RolloutLog<'_>,
    ) -> Result<usize> {
        let choice = self.decide(
            game,
            observation,
            candidates,
            forced,
            NeuralReply::original_index,
        )?;
        write_message(
            rollout.output,
            &RolloutDecision {
                request: choice.request,
                selected: choice.reply.selected(),
                log_probability: choice.reply.sampled_log_probability()?,
                critic_state: rollout.critic_state,
            },
        )?;
        Ok(choice.selected)
    }

    fn decide<'a>(
        &mut self,
        game: u32,
        observation: &'a UnitObservation,
        candidates: &'a [PrimitiveCandidate],
        forced: bool,
        validate: fn(&NeuralReply, &[usize]) -> Result<usize>,
    ) -> Result<WorkerChoice<'a>> {
        let start = Instant::now();
        let (request, order) = neural_input::request(game, observation, candidates, forced)?;
        let input = self.input.as_mut().context("worker input has closed")?;
        let reply = exchange(input, &mut self.output, &request)?;
        let selected = validate(&reply, &order)?;
        self.elapsed_us
            .push(start.elapsed().as_micros().min(u128::from(u64::MAX)) as u64);
        Ok(WorkerChoice {
            request,
            reply,
            selected,
        })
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

fn exchange(
    input: &mut impl Write,
    output: &mut impl BufRead,
    request: &NeuralRequest<'_>,
) -> Result<NeuralReply> {
    write_message(input, request)?;
    input.flush()?;
    let mut buffer = Vec::new();
    output
        .take(MAX_REPLY_BYTES)
        .read_until(b'\n', &mut buffer)?;
    ensure!(buffer.ends_with(b"\n"), "worker reply absent or too long");
    serde_json::from_slice(&buffer).context("invalid BBK worker reply")
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::io::Cursor;

    use fleetworks_contracts::bbk::Command;
    use fleetworks_contracts::bbk::GameMode;
    use fleetworks_contracts::bbk::RosterEntry;
    use fleetworks_contracts::bbk::SimulationConfig;
    use fleetworks_contracts::bbk::UnitKind;

    use super::*;
    use crate::bbk::observed_policy;
    use crate::bbk::perspective;
    use crate::bbk::GameState;

    #[test]
    fn worker_exchange_contains_only_the_unit_observation_and_eligible_actions() {
        let roster = [RosterEntry::new(UnitKind::Knight, true)];
        let (state, _) = GameState::new_with_simulation(
            &roster,
            &roster,
            42,
            SimulationConfig {
                mode: GameMode::Classic,
                initial_hour: 0,
            },
        );
        let actor = state.active().unwrap();
        let observation = perspective::observe(&state, &actor.id).unwrap();
        let candidates = observed_policy::candidates(&observation);
        let end_turn = candidates
            .iter()
            .find(|candidate| candidate.command == Command::EndTurn)
            .unwrap();
        let (request, order) =
            neural_input::request(12, &observation, std::slice::from_ref(end_turn), true).unwrap();
        let mut worker_stdin = Vec::new();
        let mut worker_stdout = Cursor::new(b"{\"selected\":0}\n");
        let reply = exchange(&mut worker_stdin, &mut worker_stdout, &request).unwrap();
        assert_eq!(reply.greedy_index(&order).unwrap(), 0);
        assert!(worker_stdin.ends_with(b"\n"));

        let wire: serde_json::Value = serde_json::from_slice(&worker_stdin).unwrap();
        let keys: BTreeSet<_> = wire
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            BTreeSet::from([
                "actions",
                "actor_route_steps",
                "event",
                "forced",
                "game",
                "observation"
            ])
        );
        assert_eq!(wire["event"], "decision");
        assert_eq!(wire["game"], 12);
        assert_eq!(wire["forced"], true);
        assert_eq!(
            wire["observation"],
            serde_json::to_value(&observation).unwrap()
        );
        let actions = wire["actions"].as_array().unwrap();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0]["kind"], "end_turn");

        let training_log = serde_json::to_value(RolloutDecision {
            request,
            selected: 0,
            log_probability: 0.0,
            critic_state: Some([0.5; 16]),
        })
        .unwrap();
        assert_eq!(training_log["critic_state"].as_array().unwrap().len(), 16);
    }
}
