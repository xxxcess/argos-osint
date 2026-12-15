//! Bounded private transport to the optional local BBK policy process.

use std::collections::VecDeque;
use std::path::Path;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use std::time::Instant;

use argos_osint_core::bbk::neural_input;
use argos_osint_core::bbk::neural_input::NeuralReply;
use argos_osint_core::bbk::neural_input::NeuralRequest;
use argos_osint_core::bbk::observed_policy::PrimitiveCandidate;
use argos_osint_core::bbk::perspective::UnitObservation;
use fleetworks_contracts::bbk::FallbackReason;
use fleetworks_contracts::bbk::BBK_LEGACY_CAPABILITY;
use fleetworks_contracts::bbk::BBK_MOE_CAPABILITY;
use serde::Deserialize;
use serde::Serialize;
use sha2::Digest as _;
use sha2::Sha256;
use tokio::io::AsyncBufReadExt as _;
use tokio::io::AsyncReadExt as _;
use tokio::io::AsyncWriteExt as _;
use tokio::io::BufReader;
use tokio::process::Child;
use tokio::process::ChildStdin;
use tokio::process::ChildStdout;
use tokio::process::Command;
use tokio::sync::Mutex;

const VARIANT: &str = "cnn-gnn-gru-tcn";
const MODEL_VERSION: u16 = 1;
const MAX_ACTIVE_GAMES: usize = 8;
const CHECKPOINT_LIMIT: u64 = 4 * 1024 * 1024;
const REQUEST_LIMIT: usize = 64 * 1024;
const REPLY_LIMIT: u64 = 1024;
const START_TIMEOUT: Duration = Duration::from_secs(12);
const DECISION_TIMEOUT: Duration = Duration::from_millis(750);
const FAILURE_COOLDOWN: Duration = Duration::from_secs(20);

/// Explicit operator-provided paths for the local CPU BBK checkpoint worker.
/// The interpreter may be a virtual environment's Python executable.
#[derive(Clone, Debug)]
pub struct NeuralPolicyPaths {
    pub python: PathBuf,
    pub runner: PathBuf,
    pub checkpoint: PathBuf,
}

pub(super) struct NeuralPolicy {
    paths: NeuralPolicyPaths,
    state: Mutex<Transport>,
}

/// The accepted reply can update memory once its command commits.
pub(super) struct PreparedChoice {
    pub index: usize,
    pub model_version: u16,
    pub checksum: String,
    generation: u64,
    game: u32,
    revision: u64,
}

#[derive(Default)]
struct Transport {
    process: Option<LiveProcess>,
    generation: u64,
    retry: Option<(Instant, FallbackReason)>,
}

impl Transport {
    fn failed(&mut self, reason: FallbackReason) -> FallbackReason {
        self.retry = Some((Instant::now() + FAILURE_COOLDOWN, reason));
        tracing::warn!(target: "bbk", %reason, "Local BBK policy unavailable");
        reason
    }
}

impl NeuralPolicy {
    pub fn new(paths: NeuralPolicyPaths) -> Self {
        Self {
            paths,
            state: Mutex::default(),
        }
    }

    /// Report only recognized pack names. Validation still happens on first use.
    pub(super) fn configured_pack(&self) -> Option<&'static str> {
        match self.paths.checkpoint.file_name()?.to_str()? {
            "fleetworks-moe.pt" => Some(BBK_MOE_CAPABILITY),
            "imitated.pt" => Some(BBK_LEGACY_CAPABILITY),
            _ => None,
        }
    }

    pub async fn choose(
        &self,
        session: &str,
        revision: u64,
        observation: &UnitObservation,
        candidates: &[PrimitiveCandidate],
    ) -> Result<PreparedChoice, FallbackReason> {
        let mut transport = self.state.try_lock().map_err(|_| FallbackReason::Busy)?;
        if let Some((until, reason)) = transport.retry {
            if Instant::now() < until {
                return Err(reason);
            }
            transport.retry = None;
        }
        // Taking the handle drops and kills an in-flight process if this future
        // is cancelled. The next call cannot read a previous request's reply.
        let mut process = match transport.process.take() {
            Some(process) => process,
            None => {
                transport.generation = transport.generation.wrapping_add(1);
                match tokio::time::timeout(
                    START_TIMEOUT,
                    LiveProcess::start(&self.paths, transport.generation),
                )
                .await
                {
                    Ok(Ok(process)) => process,
                    Ok(Err(reason)) => return Err(transport.failed(reason)),
                    Err(_) => return Err(transport.failed(FallbackReason::Timeout)),
                }
            }
        };
        let game = process.game_token(session);
        let (request, order) = neural_input::request(game, observation, candidates, false)
            .map_err(|_| FallbackReason::IncompatiblePolicy)?;
        let input = LiveDecision { revision, request };
        let reply: NeuralReply =
            match tokio::time::timeout(DECISION_TIMEOUT, process.exchange(&input)).await {
                Ok(Ok(reply)) => reply,
                Ok(Err(reason)) => return Err(transport.failed(reason)),
                Err(_) => return Err(transport.failed(FallbackReason::Timeout)),
            };
        let index = reply
            .greedy_index(&order)
            .map_err(|_| transport.failed(FallbackReason::Malformed))?;
        let picked = PreparedChoice {
            index,
            model_version: MODEL_VERSION,
            checksum: process.checksum.clone(),
            generation: process.generation,
            game,
            revision,
        };
        transport.process = Some(process);
        Ok(picked)
    }

    pub async fn commit(&self, picked: &PreparedChoice) {
        let Ok(mut transport) = tokio::time::timeout(DECISION_TIMEOUT, self.state.lock()).await
        else {
            return;
        };
        let Some(mut process) = transport.process.take() else {
            return;
        };
        if process.generation != picked.generation {
            transport.process = Some(process);
            return;
        }
        let request = CommitMemory {
            event: "commit",
            game: picked.game,
            revision: picked.revision,
        };
        match tokio::time::timeout(DECISION_TIMEOUT, process.exchange::<CommitReply>(&request))
            .await
        {
            Ok(Ok(reply)) => {
                if !reply.committed {
                    tracing::debug!(target: "bbk", "BBK policy memory restarted after eviction");
                }
                transport.process = Some(process);
            }
            Ok(Err(reason)) => {
                transport.failed(reason);
            }
            Err(_) => {
                transport.failed(FallbackReason::Timeout);
            }
        }
    }

    pub fn stop(&self) {
        if let Ok(mut transport) = self.state.try_lock() {
            transport.process = None;
        }
    }
}

#[derive(Serialize)]
struct LiveDecision<'a> {
    revision: u64,
    #[serde(flatten)]
    request: NeuralRequest<'a>,
}

#[derive(Serialize)]
struct CommitMemory {
    event: &'static str,
    game: u32,
    revision: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadyReply {
    ready: bool,
    variant: String,
    version: u16,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CommitReply {
    committed: bool,
}

struct LiveProcess {
    // `kill_on_drop` tears down a hung, cancelled or out-of-protocol worker.
    _child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    checksum: String,
    generation: u64,
    games: VecDeque<(String, u32)>,
    next_game: u32,
}

impl LiveProcess {
    async fn start(paths: &NeuralPolicyPaths, generation: u64) -> Result<Self, FallbackReason> {
        for path in [&paths.python, &paths.runner, &paths.checkpoint] {
            if !path.is_absolute() || !tokio::fs::metadata(path).await.is_ok_and(|m| m.is_file()) {
                return Err(FallbackReason::InvalidPolicy);
            }
        }
        let checksum = digest(&paths.checkpoint).await?;
        let mut child = Command::new(&paths.python)
            .arg(&paths.runner)
            .args(["serve", "--variant", VARIANT, "--checkpoint"])
            .arg(&paths.checkpoint)
            .arg("--live")
            .env_remove("PYTHONPATH")
            .env_remove("PYTHONHOME")
            .env("PYTHONNOUSERSITE", "1")
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .env("OMP_NUM_THREADS", "1")
            .env("MKL_NUM_THREADS", "1")
            .env("CUDA_VISIBLE_DEVICES", "")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| FallbackReason::Unavailable)?;
        let stdin = child.stdin.take().ok_or(FallbackReason::Unavailable)?;
        let stdout = child.stdout.take().ok_or(FallbackReason::Unavailable)?;
        let mut worker = Self {
            _child: child,
            stdin,
            stdout: BufReader::new(stdout),
            checksum,
            generation,
            games: VecDeque::new(),
            next_game: 0,
        };
        let reply: ReadyReply = worker.receive().await?;
        if !reply.ready || reply.variant != VARIANT || reply.version != MODEL_VERSION {
            return Err(FallbackReason::IncompatiblePolicy);
        }
        if digest(&paths.checkpoint).await? != worker.checksum {
            return Err(FallbackReason::InvalidPolicy);
        }
        Ok(worker)
    }

    fn game_token(&mut self, session: &str) -> u32 {
        let entry = self
            .games
            .iter()
            .position(|(key, _)| key == session)
            .and_then(|index| self.games.remove(index))
            .unwrap_or_else(|| {
                let token = self.next_game;
                self.next_game = self.next_game.wrapping_add(1);
                (session.to_owned(), token)
            });
        let token = entry.1;
        self.games.push_front(entry);
        self.games.truncate(MAX_ACTIVE_GAMES);
        token
    }

    async fn exchange<T: serde::de::DeserializeOwned>(
        &mut self,
        message: &impl Serialize,
    ) -> Result<T, FallbackReason> {
        let mut bytes = serde_json::to_vec(message).map_err(|_| FallbackReason::Malformed)?;
        if bytes.len() >= REQUEST_LIMIT {
            return Err(FallbackReason::Malformed);
        }
        bytes.push(b'\n');
        self.stdin
            .write_all(&bytes)
            .await
            .map_err(|_| FallbackReason::Unavailable)?;
        self.receive().await
    }

    async fn receive<T: serde::de::DeserializeOwned>(&mut self) -> Result<T, FallbackReason> {
        let mut bytes = Vec::new();
        (&mut self.stdout)
            .take(REPLY_LIMIT)
            .read_until(b'\n', &mut bytes)
            .await
            .map_err(|_| FallbackReason::Unavailable)?;
        if bytes.is_empty() {
            return Err(FallbackReason::Unavailable);
        }
        if bytes.last() != Some(&b'\n') {
            return Err(FallbackReason::Malformed);
        }
        serde_json::from_slice(&bytes).map_err(|_| FallbackReason::Malformed)
    }
}

async fn digest(path: &Path) -> Result<String, FallbackReason> {
    let file = tokio::fs::File::open(path)
        .await
        .map_err(|_| FallbackReason::InvalidPolicy)?;
    let mut bytes = Vec::new();
    file.take(CHECKPOINT_LIMIT + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(|_| FallbackReason::InvalidPolicy)?;
    if bytes.is_empty() || bytes.len() as u64 > CHECKPOINT_LIMIT {
        return Err(FallbackReason::InvalidPolicy);
    }
    tokio::task::spawn_blocking(move || format!("{:x}", Sha256::digest(bytes)))
        .await
        .map_err(|_| FallbackReason::InvalidPolicy)
}

#[cfg(all(test, unix))]
pub(super) fn fake_policy_paths(root: &Path, decision: &str) -> NeuralPolicyPaths {
    let runner = root.join("worker.sh");
    let checkpoint = root.join("weights.pt");
    std::fs::write(&checkpoint, b"fake local test checkpoint").unwrap();
    std::fs::write(
        &runner,
        format!(
            r#"printf '%s\n' '{{"ready":true,"variant":"cnn-gnn-gru-tcn","version":1}}'
while IFS= read -r row; do
case "$row" in
    *'"event":"commit"'*) printf '%s\n' '{{"committed":true}}' ;;
    *) printf '%s\n' '{decision}' ;;
esac
done
"#,
        ),
    )
    .unwrap();
    NeuralPolicyPaths {
        python: PathBuf::from("/bin/sh"),
        runner,
        checkpoint,
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use argos_osint_core::bbk::observed_policy;
    use argos_osint_core::bbk::perspective;
    use argos_osint_core::bbk::rules::GameState;
    use fleetworks_contracts::bbk::RosterEntry;
    use fleetworks_contracts::bbk::SimulationConfig;
    use fleetworks_contracts::bbk::UnitKind;

    #[test]
    fn catalog_identifies_configured_packs_without_starting_the_worker() {
        for (checkpoint, expected) in [
            ("fleetworks-moe.pt", Some(BBK_MOE_CAPABILITY)),
            ("imitated.pt", Some(BBK_LEGACY_CAPABILITY)),
            ("other.pt", None),
        ] {
            let policy = NeuralPolicy::new(NeuralPolicyPaths {
                checkpoint: Path::new("models/bbk").join(checkpoint),
                python: PathBuf::new(),
                runner: PathBuf::new(),
            });
            assert_eq!(policy.configured_pack(), expected);
        }
    }

    fn observation() -> UnitObservation {
        let roster = [RosterEntry::new(UnitKind::Knight, true)];
        let state =
            GameState::new_with_simulation(&roster, &roster, 9, SimulationConfig::default()).0;
        perspective::observe(&state, &state.active().unwrap().id).unwrap()
    }

    #[tokio::test]
    async fn worker_maps_greedy_index_and_accepts_one_commit() {
        let root = tempfile::tempdir().unwrap();
        let policy = NeuralPolicy::new(fake_policy_paths(root.path(), r#"{"selected":0}"#));
        let view = observation();
        let candidates = observed_policy::candidates(&view);
        let (_, order) = neural_input::request(0, &view, &candidates, false).unwrap();
        let choice = policy
            .choose("session", 1, &view, &candidates)
            .await
            .unwrap();
        assert_eq!(choice.index, order[0]);
        assert_eq!(choice.checksum.len(), 64);
        policy.commit(&choice).await;
        assert!(policy
            .choose("session", 2, &view, &candidates)
            .await
            .is_ok());
    }

    #[tokio::test]
    async fn worker_rejects_a_reply_outside_the_issued_choices() {
        let root = tempfile::tempdir().unwrap();
        let policy = NeuralPolicy::new(fake_policy_paths(root.path(), r#"{"selected":200}"#));
        let view = observation();
        let candidates = observed_policy::candidates(&view);
        assert!(matches!(
            policy.choose("session", 1, &view, &candidates).await,
            Err(FallbackReason::Malformed)
        ));
    }
}
