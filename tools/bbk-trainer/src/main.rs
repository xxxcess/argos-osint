//! Offline simulations and policy training on the same pure BBK engine the app uses.

// The backend crate also builds RocksDB and workstation services. Compile only
// the engine modules for this offline binary, with the workspace lockfile.
#[allow(dead_code, unused_imports)]
#[path = "../../../crates/argos-osint-core/src/bbk/mod.rs"]
mod bbk;
mod dataset;
mod matches;
mod report;
mod train;

use std::fs;
use std::io::BufWriter;
use std::io::Read;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;

use anyhow::Context as _;
use anyhow::Result;
use clap::Parser;
use clap::Subcommand;
use serde::Serialize;

#[derive(Parser)]
#[command(about, version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Compare the same seeded games under V2 and V3.
    Balance {
        #[arg(long, value_enum, default_value_t = matches::Suite::Calibration)]
        suite: matches::Suite,
        /// Each pairing has two initiative orders and both seats per seed.
        #[arg(long, default_value_t = 10, value_parser = clap::value_parser!(u16).range(1..=128))]
        seeds: u16,
        #[arg(long, default_value_t = 2, value_parser = clap::value_parser!(u8).range(1..=8))]
        jobs: u8,
        /// Re-run the same matrix with this model on both teams under V3.
        #[arg(long)]
        model: Option<PathBuf>,
        #[arg(long)]
        output: PathBuf,
    },
    /// Write versioned V3, search-labelled candidate groups from complete games.
    Generate {
        #[arg(long, value_enum, default_value_t = dataset::Split::Train)]
        split: dataset::Split,
        #[arg(long, default_value_t = 1000, value_parser = clap::value_parser!(u32).range(1..=100_000))]
        games: u32,
        #[arg(long, default_value_t = 32, value_parser = clap::value_parser!(u16).range(1..=256))]
        rollouts: u16,
        #[arg(long, default_value_t = 3, value_parser = clap::value_parser!(u8).range(1..=8))]
        horizon: u8,
        #[arg(long, default_value_t = 2, value_parser = clap::value_parser!(u8).range(1..=8))]
        jobs: u8,
        #[arg(long, default_value_t = 0)]
        seed: u64,
        /// Repeat for the completed calibration, varied and unequal V2/V3 suites.
        #[arg(long)]
        balance_report: Vec<PathBuf>,
        /// Optionally mix in self-play by an existing checkpoint.
        #[arg(long)]
        checkpoint: Option<PathBuf>,
        #[arg(long)]
        output: PathBuf,
    },
    /// Fit candidate rankings on CPU and export native-compatible FP32 weights.
    Train {
        #[arg(long)]
        dataset: PathBuf,
        #[arg(long)]
        validation: Option<PathBuf>,
        #[arg(long)]
        checkpoint: Option<PathBuf>,
        #[arg(long, default_value_t = 3, value_parser = clap::value_parser!(u8).range(1..=40))]
        epochs: u8,
        #[arg(long, default_value_t = 128, value_parser = clap::value_parser!(u16).range(1..=512))]
        batch_size: u16,
        #[arg(long, default_value_t = 5)]
        seed: u64,
        #[arg(long)]
        output: PathBuf,
    },
    /// Evaluate a candidate against independent held-out opponents.
    Evaluate {
        #[arg(long)]
        model: PathBuf,
        #[arg(long)]
        previous_model: Option<PathBuf>,
        #[arg(long, default_value_t = 10, value_parser = clap::value_parser!(u16).range(1..=128))]
        seeds: u16,
        #[arg(long, default_value_t = 2, value_parser = clap::value_parser!(u8).range(1..=8))]
        jobs: u8,
        #[arg(long)]
        output: PathBuf,
    },
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Balance {
            suite,
            seeds,
            jobs,
            model,
            output,
        } => {
            let model = load_model(model.as_deref())?;
            let result = report::balance(suite, seeds, jobs, model.as_ref())?;
            write_json(&output, &result)
        }
        Command::Generate {
            split,
            games,
            rollouts,
            horizon,
            jobs,
            seed,
            balance_report,
            checkpoint,
            output,
        } => {
            if games > 1000 || !balance_report.is_empty() {
                report::verify_calibration(&balance_report)?;
            }
            let checkpoint = load_model(checkpoint.as_deref())?;
            let summary = dataset::generate(
                &output,
                dataset::Generation {
                    split,
                    games,
                    rollouts,
                    horizon,
                    jobs,
                    seed,
                },
                checkpoint.as_ref(),
            )?;
            println!("{}", serde_json::to_string(&summary)?);
            Ok(())
        }
        Command::Train {
            dataset,
            validation,
            checkpoint,
            epochs,
            batch_size,
            seed,
            output,
        } => {
            let checkpoint = load_model(checkpoint.as_deref())?;
            let (model, receipt) = train::train(
                &dataset,
                validation.as_deref(),
                checkpoint.as_ref(),
                epochs,
                usize::from(batch_size),
                seed,
            )?;
            write_file(&output, |writer| Ok(writer.write_all(&model.to_bytes())?))?;
            println!("{}", serde_json::to_string(&receipt)?);
            Ok(())
        }
        Command::Evaluate {
            model,
            previous_model,
            seeds,
            jobs,
            output,
        } => {
            let candidate = load_model(Some(&model))?.context("candidate model required")?;
            let previous = load_model(previous_model.as_deref())?;
            let result = report::evaluate(&candidate, previous.as_ref(), seeds, jobs)?;
            write_json(&output, &result)
        }
    }
}

fn load_model(path: Option<&Path>) -> Result<Option<bbk::policy::Policy>> {
    path.map(|path| {
        let file = fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
        let mut bytes = Vec::with_capacity(bbk::policy::MODEL_BYTES);
        file.take((bbk::policy::MODEL_BYTES + 1) as u64)
            .read_to_end(&mut bytes)?;
        bbk::policy::Policy::from_bytes(&bytes).with_context(|| format!("load {}", path.display()))
    })
    .transpose()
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
