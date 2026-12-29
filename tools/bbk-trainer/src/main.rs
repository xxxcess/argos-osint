//! Offline BBK and dataset policy benchmarks using the pure application engines.

#[allow(dead_code, unused_imports)]
#[path = "../../../crates/argos-osint-core/src/analysis.rs"]
mod analysis;

// Offline scoring retains the baseline interpretation without a Tokio runtime.
mod analysis_decoding {
    pub fn decoding() -> fleetworks_contracts::analysis::StudioDecoding {
        fleetworks_contracts::analysis::StudioDecoding::Baseline
    }
}
mod discovery_v2;
mod gnn_benchmark;
#[path = "../../../crates/argos-osint-core/src/graph_policy.rs"]
mod graph_policy;
mod matches;
mod neural_benchmark;
mod predictive;
mod report;
#[allow(dead_code)]
mod sampled;
mod simulation;
mod telemetry;

use std::fs;
use std::io;
use std::io::BufWriter;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;

use anyhow::Context as _;
use anyhow::Result;
use clap::Args;
use clap::Parser;
use clap::Subcommand;
use fleetworks_bbk_engine as bbk;
use serde::Serialize;

use crate::neural_benchmark::Worker;
use crate::neural_benchmark::WorkerMode;
use crate::simulation::MatchSchedule;

#[derive(Parser)]
#[command(about, version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Args)]
struct NeuralMatchArgs {
    #[arg(long, value_enum, default_value_t = simulation::ModeSuite::ClassicControl)]
    mode_suite: simulation::ModeSuite,
    /// Balance 2v2 and 3v3 within each mode.
    #[arg(long)]
    squads: bool,
    #[arg(long, default_value = "python3")]
    python: PathBuf,
    #[arg(long)]
    worker: PathBuf,
    #[arg(long)]
    checkpoint: PathBuf,
    /// Play a frozen greedy checkpoint from the opposite seat.
    #[arg(long)]
    opponent_checkpoint: Option<PathBuf>,
    #[arg(long, value_enum)]
    variant: neural_benchmark::Variant,
}

impl NeuralMatchArgs {
    fn schedule(&self, pairs: u32, seed: u64) -> Result<MatchSchedule> {
        MatchSchedule::new(pairs, seed, self.mode_suite, self.squads)
    }

    fn spawn(&self, mode: WorkerMode) -> Result<(Worker, Option<Worker>)> {
        let spawn = |checkpoint: &Path, mode| {
            Worker::spawn(&self.python, &self.worker, checkpoint, self.variant, mode)
        };
        let learner = spawn(&self.checkpoint, mode)?;
        let opponent = self
            .opponent_checkpoint
            .as_deref()
            .map(|checkpoint| spawn(checkpoint, WorkerMode::Greedy))
            .transpose()?;
        Ok((learner, opponent))
    }
}

#[derive(Subcommand)]
enum Command {
    /// Compare seeded games under V2 and V3 using deterministic policies.
    Balance {
        #[arg(long, value_enum, default_value_t = matches::Suite::Calibration)]
        suite: matches::Suite,
        /// Each pairing has two initiative orders and both seats per seed.
        #[arg(long, default_value_t = 10, value_parser = clap::value_parser!(u16).range(1..=128))]
        seeds: u16,
        #[arg(long, default_value_t = 2, value_parser = clap::value_parser!(u8).range(1..=8))]
        jobs: u8,
        #[arg(long)]
        output: PathBuf,
    },
    /// Run version-4 games and optionally emit unit-local transitions as JSONL.
    Simulate {
        #[arg(long, default_value_t = simulation::DEFAULT_GAMES, value_parser = clap::value_parser!(u32).range(1..=100_000))]
        games: u32,
        #[arg(long, default_value_t = 0)]
        seed: u64,
        #[arg(long, value_enum, default_value_t = simulation::Split::Train)]
        split: simulation::Split,
        #[arg(long)]
        transitions: Option<PathBuf>,
    },
    /// Train a graph policy readout and compare it with the planner on paired held-out games.
    BenchmarkPolicy {
        #[arg(long, default_value_t = 96, value_parser = clap::value_parser!(u32).range(1..=512))]
        training_games: u32,
        #[arg(long, default_value_t = 48, value_parser = clap::value_parser!(u32).range(1..=256))]
        pairs: u32,
        #[arg(long, default_value_t = 42)]
        seed: u64,
    },
    /// Export observation-only planner decisions for offline neural training as JSONL.
    NeuralTraining {
        #[arg(long, default_value_t = 96, value_parser = clap::value_parser!(u32).range(1..=512))]
        games: u32,
        #[arg(long, default_value_t = 42)]
        seed: u64,
        #[arg(long, value_enum, default_value_t = simulation::ModeSuite::ClassicControl)]
        mode_suite: simulation::ModeSuite,
    },
    /// Export hidden-target search teacher decisions using the BBK neural ABI.
    DiscoveryV2Training(discovery_v2::TrainingArgs),
    /// Compare search strategies on paired, held-out hidden-target BBK boards.
    DiscoveryV2Benchmark(discovery_v2::BenchmarkArgs),
    /// Compare a trained neural policy with the planner or a frozen checkpoint.
    BenchmarkNeural {
        #[arg(long, default_value_t = 48, value_parser = clap::value_parser!(u32).range(1..=256))]
        pairs: u32,
        #[arg(long, default_value_t = 42)]
        seed: u64,
        /// Reset recurrent memory for each decision, retaining the temporal window.
        #[arg(long)]
        reset_gru: bool,
        /// Experimental observation-only movement lookahead against the same MoE.
        #[arg(long)]
        predictive_worker: Option<PathBuf>,
        /// Compare legacy exhaustive, new exhaustive or exact new pruned scoring.
        #[arg(long, requires = "predictive_worker")]
        predictive_scoring: Option<neural_benchmark::PredictiveScoring>,
        #[command(flatten)]
        matchup: NeuralMatchArgs,
    },
    /// Sample a trained neural policy on training starts and emit JSONL.
    RolloutNeural {
        #[arg(long, default_value_t = 48, value_parser = clap::value_parser!(u32).range(1..=256))]
        pairs: u32,
        #[arg(long, default_value_t = 17319)]
        seed: u64,
        /// Export pooled authoritative squad state to the trainer's JSONL.
        #[arg(long, requires = "squads")]
        centralized_critic: bool,
        #[command(flatten)]
        matchup: NeuralMatchArgs,
    },
    /// Export synthetic dataset cases with production lens verification receipts.
    DatasetFixtures,
    /// Verify sampled weights and replay their cross-runtime probes.
    ValidateSampledPolicy {
        #[arg(long)]
        input: PathBuf,
        /// Recompute decisions for the synthetic test partition.
        #[arg(long)]
        replay: Option<PathBuf>,
    },
    /// Produce verified observations from anonymous JSONL tables on stdin.
    EncodeSampled {
        /// Write bounded diagnostic JSONL to a new file.
        #[arg(long)]
        diagnostics: Option<PathBuf>,
    },
    /// Compare primary and expanded sampled proposals offline on identical JSONL tables.
    CompareSampledFields {
        #[arg(long)]
        input: PathBuf,
        /// Audit all admitted plans and replay Embedded selection after ranking.
        #[arg(long)]
        audit_selection: bool,
    },
    /// Run a frozen model against JSONL tables without exporting features.
    EvaluateSampled {
        #[arg(long)]
        input: PathBuf,
        /// Write bounded diagnostic JSONL to a new file.
        #[arg(long)]
        diagnostics: Option<PathBuf>,
    },
    /// Export independent sampled profile scenarios, or replay a fitted policy against them.
    SampledFixtures {
        #[arg(long)]
        validate: Option<PathBuf>,
    },
    /// Validate an exported dataset decision model and its cross-runtime probes.
    ValidateDatasetPolicy {
        #[arg(long)]
        input: PathBuf,
    },
    /// Profile the message-passing inference prototype on a synthetic graph.
    ProfileEncoder,
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Balance {
            suite,
            seeds,
            jobs,
            output,
        } => write_json(&output, &report::balance(suite, seeds, jobs)?),
        Command::Simulate {
            games,
            seed,
            split,
            transitions,
        } => {
            let report = if let Some(path) = transitions {
                write_file(&path, |writer| {
                    simulation::simulate(games, seed, split, Some(writer))
                })?
            } else {
                simulation::simulate(games, seed, split, None)?
            };
            println!("{}", serde_json::to_string_pretty(&report)?);
            Ok(())
        }
        Command::BenchmarkPolicy {
            training_games,
            pairs,
            seed,
        } => {
            let report = simulation::benchmark_policy(training_games, pairs, seed)?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            Ok(())
        }
        Command::NeuralTraining {
            games,
            seed,
            mode_suite,
        } => {
            let mut output = BufWriter::new(io::stdout().lock());
            simulation::write_neural_training(games, seed, mode_suite, &mut output)
        }
        Command::DiscoveryV2Training(args) => {
            let mut output = BufWriter::new(io::stdout().lock());
            discovery_v2::write_training(args, &mut output)
        }
        Command::DiscoveryV2Benchmark(args) => {
            let report = discovery_v2::benchmark(args)?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            Ok(())
        }
        Command::BenchmarkNeural {
            pairs,
            seed,
            reset_gru,
            predictive_worker,
            predictive_scoring,
            matchup,
        } => {
            let schedule = matchup.schedule(pairs, seed)?;
            let mode = if let Some(script) = predictive_worker {
                anyhow::ensure!(
                    !reset_gru
                        && matches!(matchup.variant, neural_benchmark::Variant::Fused)
                        && matchup.opponent_checkpoint.as_ref() == Some(&matchup.checkpoint),
                    "predictive benchmark requires the same fused checkpoint on both seats"
                );
                WorkerMode::Predictive(script, predictive_scoring.unwrap_or_default())
            } else if reset_gru {
                WorkerMode::GreedyResetGru
            } else {
                WorkerMode::Greedy
            };
            let (worker, opponent) = matchup.spawn(mode)?;
            let report = simulation::benchmark_neural(schedule, matchup.variant, worker, opponent)?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            Ok(())
        }
        Command::RolloutNeural {
            pairs,
            seed,
            centralized_critic,
            matchup,
        } => {
            let schedule = matchup.schedule(pairs, seed)?;
            let (worker, opponent) = matchup.spawn(WorkerMode::Sample(seed))?;
            let mut output = BufWriter::new(io::stdout().lock());
            simulation::write_neural_rollout(
                schedule,
                worker,
                opponent,
                centralized_critic,
                &mut output,
            )
        }
        Command::ValidateSampledPolicy { input, replay } => {
            sampled::stream::validate(&input, replay.as_deref())
        }
        Command::EncodeSampled { diagnostics } => {
            sampled::stream::stream(None, diagnostics.as_deref())
        }
        Command::CompareSampledFields {
            input,
            audit_selection,
        } => sampled::stream::compare_fields(&input, audit_selection),
        Command::EvaluateSampled { input, diagnostics } => {
            sampled::stream::stream(Some(&input), diagnostics.as_deref())
        }
        Command::SampledFixtures { validate } => sampled::run(validate.as_deref()),
        Command::DatasetFixtures => sampled::dataset_fixture::write_fixtures(),
        Command::ValidateDatasetPolicy { input } => {
            let bytes = fs::read(&input).with_context(|| format!("read {}", input.display()))?;
            analysis::deep_sets::DeepSetsPolicy::from_json(&bytes)
                .context("validate the dataset model and its inference probes")?;
            Ok(())
        }
        Command::ProfileEncoder => {
            println!(
                "{}",
                serde_json::to_string_pretty(&graph_policy::profile_fixture()?)?
            );
            Ok(())
        }
    }
}

fn write_json(output: &Path, value: &impl Serialize) -> Result<()> {
    write_file(output, |writer| {
        serde_json::to_writer_pretty(&mut *writer, value)?;
        writer.write_all(b"\n")?;
        Ok(())
    })
}

fn write_file<T>(
    output: &Path,
    write: impl FnOnce(&mut BufWriter<&mut fs::File>) -> Result<T>,
) -> Result<T> {
    let parent = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    let mut writer = BufWriter::new(temp.as_file_mut());
    let result = write(&mut writer)?;
    writer.flush()?;
    drop(writer);
    temp.persist(output)
        .with_context(|| format!("publish {}", output.display()))?;
    Ok(result)
}
