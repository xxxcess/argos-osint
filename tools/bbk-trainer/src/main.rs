//! Offline BBK and dataset policy benchmarks using the pure application engines.

#[allow(dead_code, unused_imports)]
#[path = "../../../crates/argos-osint-core/src/analysis.rs"]
mod analysis;
// The backend crate also builds RocksDB and workstation services. Compile only
// the engine modules for this offline binary, with the workspace lockfile.
#[allow(dead_code, unused_imports)]
#[path = "../../../crates/argos-osint-core/src/bbk/mod.rs"]
mod bbk;
mod dataset_fixture;
mod gnn_benchmark;
#[path = "../../../crates/argos-osint-core/src/graph_policy.rs"]
mod graph_policy;
mod matches;
mod neural_benchmark;
mod report;
mod simulation;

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
use serde::Serialize;

#[derive(Parser)]
#[command(about, version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Args)]
struct NeuralWorkerArgs {
    #[arg(long, default_value = "python3")]
    python: PathBuf,
    #[arg(long)]
    worker: PathBuf,
    #[arg(long)]
    checkpoint: PathBuf,
    #[arg(long, value_enum)]
    variant: neural_benchmark::Variant,
}

impl NeuralWorkerArgs {
    fn spawn(&self, sample_seed: Option<u64>) -> Result<neural_benchmark::Worker> {
        neural_benchmark::Worker::spawn(
            &self.python,
            &self.worker,
            &self.checkpoint,
            self.variant,
            sample_seed,
        )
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
    /// Compare one trained neural variant with the planner using held-out games.
    BenchmarkNeural {
        #[arg(long, default_value_t = 48, value_parser = clap::value_parser!(u32).range(1..=256))]
        pairs: u32,
        #[arg(long, default_value_t = 42)]
        seed: u64,
        #[arg(long, value_enum, default_value_t = simulation::ModeSuite::ClassicControl)]
        mode_suite: simulation::ModeSuite,
        #[command(flatten)]
        worker: NeuralWorkerArgs,
    },
    /// Sample a trained neural policy against the planner on training starts, as JSONL.
    RolloutNeural {
        #[arg(long, default_value_t = 48, value_parser = clap::value_parser!(u32).range(1..=256))]
        pairs: u32,
        #[arg(long, default_value_t = 17319)]
        seed: u64,
        #[arg(long, value_enum, default_value_t = simulation::ModeSuite::ClassicControl)]
        mode_suite: simulation::ModeSuite,
        #[command(flatten)]
        worker: NeuralWorkerArgs,
    },
    /// Export synthetic dataset cases with production lens verification receipts.
    DatasetFixtures,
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
        Command::BenchmarkNeural {
            pairs,
            seed,
            mode_suite,
            worker,
        } => {
            let report = simulation::benchmark_neural(
                pairs,
                seed,
                mode_suite,
                worker.variant,
                worker.spawn(None)?,
            )?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            Ok(())
        }
        Command::RolloutNeural {
            pairs,
            seed,
            mode_suite,
            worker,
        } => {
            let mut output = BufWriter::new(io::stdout().lock());
            simulation::write_neural_rollout(
                pairs,
                seed,
                mode_suite,
                worker.spawn(Some(seed))?,
                &mut output,
            )
        }
        Command::DatasetFixtures => dataset_fixture::write_fixtures(),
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
