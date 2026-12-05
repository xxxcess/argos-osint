//! BBK app service: transport-neutral handlers over the shared repository.
//!
//! One [`BbkService`] lives in the Embedded companion. It serializes work per session
//! (different sessions progress independently), keeps planning off async worker
//! threads, and commits every atomic action before acknowledging it. Ownership comes
//! from the trusted registered workstation, never from request fields. Manual play,
//! history and replay need no network and no inference; Auto pilot runs only while
//! the Assistant reports ready, and Auto pilot units play manually otherwise.

use std::collections::HashMap;
use std::future::Future;
use std::hash::BuildHasher;
use std::hash::Hasher;
use std::pin::Pin;
use std::sync::atomic::AtomicU8;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

use argos_osint_core::bbk::autopilot::Decision;
use argos_osint_core::bbk::perspective;
use argos_osint_core::bbk::planner;
use argos_osint_core::bbk::rules::Actor;
use argos_osint_core::bbk::rules::GameState;
use argos_osint_core::storage::bbk as store;
use argos_osint_core::storage::repo::Repository;
use argos_osint_core::storage::tx::TxError;
use axum::http::StatusCode;
use fleetworks_contracts::bbk::AppEntry;
use fleetworks_contracts::bbk::AppPhase;
use fleetworks_contracts::bbk::AppsStatus;
use fleetworks_contracts::bbk::AutopilotAvailability;
use fleetworks_contracts::bbk::AutopilotRequest;
use fleetworks_contracts::bbk::Candidates;
use fleetworks_contracts::bbk::CandidatesQuery;
use fleetworks_contracts::bbk::Command;
use fleetworks_contracts::bbk::CommandReceipt;
use fleetworks_contracts::bbk::CommandRequest;
use fleetworks_contracts::bbk::ControlRequest;
use fleetworks_contracts::bbk::Controller;
use fleetworks_contracts::bbk::DecisionSource;
use fleetworks_contracts::bbk::EventRecord;
use fleetworks_contracts::bbk::HistoryPage;
use fleetworks_contracts::bbk::HistoryQuery;
use fleetworks_contracts::bbk::Rejection;
use fleetworks_contracts::bbk::RejectionCode;
use fleetworks_contracts::bbk::Ruleset;
use fleetworks_contracts::bbk::SessionCreateRequest;
use fleetworks_contracts::bbk::SessionQuery;
use fleetworks_contracts::bbk::SessionStatus;
use fleetworks_contracts::bbk::SessionView;
use fleetworks_contracts::bbk::SessionsPage;
use fleetworks_contracts::bbk::SessionsQuery;
use fleetworks_contracts::bbk::Team;
use fleetworks_contracts::bbk::TurnRecord;
use fleetworks_contracts::bbk::BBK_APP_ID;
use fleetworks_contracts::bbk::BBK_SUBTITLE;
use fleetworks_contracts::bbk::BBK_TITLE;
use fleetworks_contracts::qa_worker::QaChoiceRequest;
use sha2::Digest;
use sha2::Sha256;

use crate::ApiError;

const PHASE_STARTING: u8 = 0;
const PHASE_READY: u8 = 1;
const PHASE_UNAVAILABLE: u8 = 2;

/// Maximum plan selections per Auto pilot turn: one, plus one after a material interruption.
const MAX_SELECTIONS: usize = 2;
/// Upper bound on one model choice, including waiting for the shared worker.
const CHOICE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(4);

/// Future returned by a [`PlanChooser`].
pub type ChoiceFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Option<String>, String>> + Send + 'a>>;

/// The shared admitted model, seen only through an isolated constrained choice.
///
/// The Embedded companion implements this over the Inbox model owner. It returns the
/// selected option label, `None` when the model could not score the options, or an
/// error when the worker is unavailable or busy.
pub trait PlanChooser: Send + Sync + 'static {
    fn choose(&self, request: QaChoiceRequest) -> ChoiceFuture<'_>;
}

fn not_found() -> ApiError {
    ApiError(StatusCode::NOT_FOUND, "BBK game not found")
}

fn bad_request() -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, "Invalid BBK request")
}

fn unavailable() -> ApiError {
    ApiError(StatusCode::SERVICE_UNAVAILABLE, "BBK is not ready")
}

fn storage(error: TxError) -> ApiError {
    crate::internal(error)
}

/// The Embedded BBK service handle. Cloning shares the same sessions and health.
#[derive(Clone)]
pub struct BbkService {
    inner: Arc<Inner>,
}

struct Inner {
    repo: Repository,
    phase: AtomicU8,
    // shortcut: one lock per session ever opened, kept for the process lifetime; prune
    // finished sessions if a workstation ever keeps thousands of games.
    sessions: std::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    chooser: std::sync::RwLock<Option<Arc<dyn PlanChooser>>>,
}

impl BbkService {
    /// A service over the companion's shared repository; reports `Starting` until [`Self::start`].
    #[must_use]
    pub fn new(repo: Repository) -> Self {
        Self {
            inner: Arc::new(Inner {
                repo,
                phase: AtomicU8::new(PHASE_STARTING),
                sessions: std::sync::Mutex::new(HashMap::new()),
                chooser: std::sync::RwLock::new(None),
            }),
        }
    }

    /// Verify the BBK tables on the shared datastore and report health.
    pub async fn start(&self) -> bool {
        let probe = self
            .inner
            .repo
            .db()
            .query("SELECT VALUE id FROM bbk_session LIMIT 1")
            .await
            .and_then(|result| result.check());
        let phase = if probe.is_ok() {
            PHASE_READY
        } else {
            PHASE_UNAVAILABLE
        };
        self.inner.phase.store(phase, Ordering::Release);
        phase == PHASE_READY
    }

    /// Stop accepting work (companion shutdown). Committed sessions stay authoritative.
    pub fn stop(&self) {
        self.inner.phase.store(PHASE_UNAVAILABLE, Ordering::Release);
        self.set_chooser(None);
    }

    /// Attach (or detach) the shared model used for Auto pilot choices.
    pub fn set_chooser(&self, chooser: Option<Arc<dyn PlanChooser>>) {
        *self
            .inner
            .chooser
            .write()
            .expect("BBK chooser lock is never poisoned") = chooser;
    }

    fn chooser(&self) -> Option<Arc<dyn PlanChooser>> {
        self.inner
            .chooser
            .read()
            .expect("BBK chooser lock is never poisoned")
            .clone()
    }

    async fn select(&self, state: &GameState, plans: &[planner::Plan]) -> (usize, DecisionSource) {
        select_plan(self.chooser(), state, plans).await
    }
}

/// Pick a plan index: the model's validated choice, else the top plan (fallback).
async fn select_plan(
    chooser: Option<Arc<dyn PlanChooser>>,
    state: &GameState,
    plans: &[planner::Plan],
) -> (usize, DecisionSource) {
    let Some(chooser) = chooser.filter(|_| plans.len() >= 2) else {
        return (0, DecisionSource::Fallback);
    };
    let Some(team) = state.active().map(|unit| unit.team) else {
        return (0, DecisionSource::Fallback);
    };
    let belief = perspective::belief_state(state, team);
    let rules = Ruleset::for_version(state.ruleset).unwrap_or(Ruleset::current());
    let Some(prompt) = argos_osint_core::bbk::autopilot::prompt(&belief, rules, plans) else {
        return (0, DecisionSource::Fallback);
    };
    let decision = Decision::id(state.revision, state.controller_epoch);
    let request = QaChoiceRequest::new(
        decision.clone(),
        prompt,
        argos_osint_core::bbk::autopilot::labels(plans),
    );
    let started = Instant::now();
    let outcome = tokio::time::timeout(CHOICE_TIMEOUT, chooser.choose(request)).await;
    let chosen_ms = started.elapsed().as_millis();
    let index = match outcome {
        Ok(Ok(Some(label))) => {
            Decision::from_label(&decision, &label).plan_index(&decision, plans.len())
        }
        _ => None,
    };
    tracing::info!(
        target: "bbk",
        chosen_ms,
        model_choice = index.is_some(),
        "Auto pilot choice"
    );
    match index {
        Some(index) => (index, DecisionSource::Autopilot),
        None => (0, DecisionSource::Fallback),
    }
}

impl BbkService {
    /// Current service health.
    #[must_use]
    pub fn phase(&self) -> AppPhase {
        match self.inner.phase.load(Ordering::Acquire) {
            PHASE_READY => AppPhase::Ready,
            PHASE_UNAVAILABLE => AppPhase::Unavailable,
            _ => AppPhase::Starting,
        }
    }

    fn require_ready(&self) -> Result<(), ApiError> {
        if self.phase() == AppPhase::Ready {
            Ok(())
        } else {
            Err(unavailable())
        }
    }

    fn session_lock(&self, session: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut sessions = self
            .inner
            .sessions
            .lock()
            .expect("BBK session lock map is never poisoned");
        Arc::clone(sessions.entry(session.to_owned()).or_default())
    }

    /// Installed apps for this workstation.
    pub(crate) async fn apps(&self, owner: &str) -> Result<AppsStatus, ApiError> {
        let phase = self.phase();
        let resume_session = if phase == AppPhase::Ready {
            store::resumable(&self.inner.repo, owner)
                .await
                .map_err(storage)?
        } else {
            None
        };
        let detail = match phase {
            AppPhase::Ready => None,
            AppPhase::Starting => Some("BBK is starting".to_owned()),
            AppPhase::Unavailable => Some("BBK storage is unavailable".to_owned()),
        };
        Ok(AppsStatus {
            apps: vec![AppEntry {
                id: BBK_APP_ID.to_owned(),
                title: BBK_TITLE.to_owned(),
                subtitle: BBK_SUBTITLE.to_owned(),
                phase,
                detail,
                resume_session,
            }],
        })
    }

    async fn load(&self, owner: &str, session: &str) -> Result<store::SessionRecord, ApiError> {
        store::load(&self.inner.repo, owner, session)
            .await
            .map_err(storage)?
            .ok_or_else(not_found)
    }

    /// Start a game. A retried request ID returns the game it already created.
    pub(crate) async fn create(
        &self,
        owner: &str,
        request: SessionCreateRequest,
        autopilot: AutopilotAvailability,
    ) -> Result<SessionView, ApiError> {
        self.require_ready()?;
        let rules = Ruleset::current();
        request.validate(rules).map_err(|_| bad_request())?;
        let session = session_id(owner, &request.request_id);
        let lock = self.session_lock(&session);
        let _guard = lock.lock().await;
        if let Some(existing) = store::load(&self.inner.repo, owner, &session)
            .await
            .map_err(storage)?
        {
            return Ok(perspective::project(
                &existing.state,
                Team::P1,
                &existing.meta,
                autopilot,
            ));
        }
        let now = chrono::Utc::now();
        let meta = perspective::SessionMeta {
            session: session.clone(),
            name: request
                .name
                .clone()
                .unwrap_or_else(|| format!("Game {}", now.format("%Y-%m-%d %H:%M"))),
            created_at: now.to_rfc3339(),
        };
        let (state, events) = GameState::new(rules, &request.p1, &request.p2, fresh_seed(&session));
        store::create(&self.inner.repo, owner, &meta, &state, &events)
            .await
            .map_err(storage)?;
        Ok(perspective::project(&state, Team::P1, &meta, autopilot))
    }

    /// Page sessions, newest first.
    pub(crate) async fn sessions(
        &self,
        owner: &str,
        query: SessionsQuery,
    ) -> Result<SessionsPage, ApiError> {
        self.require_ready()?;
        let limit = query.validate().map_err(|_| bad_request())?;
        store::list(&self.inner.repo, owner, query.cursor.as_deref(), limit)
            .await
            .map_err(storage)
    }

    /// The live head for one perspective.
    pub(crate) async fn view(
        &self,
        owner: &str,
        query: SessionQuery,
        autopilot: AutopilotAvailability,
    ) -> Result<SessionView, ApiError> {
        self.require_ready()?;
        let record = self.load(owner, &query.session).await?;
        Ok(perspective::project(
            &record.state,
            query.perspective,
            &record.meta,
            autopilot,
        ))
    }

    /// Recorded turns for one perspective. Playback reads recorded outcomes only.
    pub(crate) async fn history(
        &self,
        owner: &str,
        query: HistoryQuery,
    ) -> Result<HistoryPage, ApiError> {
        self.require_ready()?;
        let limit = query.validate().map_err(|_| bad_request())?;
        let record = self.load(owner, &query.session).await?;
        let (turns, more) =
            store::history(&self.inner.repo, &query.session, query.after_turn, limit)
                .await
                .map_err(storage)?;
        let next_after_turn = if more {
            turns.last().map(|turn| turn.turn)
        } else {
            None
        };
        let turns = turns
            .into_iter()
            .map(|turn| TurnRecord {
                turn: turn.turn,
                unit: (!turn.unit.is_empty()).then_some(turn.unit),
                controller: turn.controller,
                source: turn.source,
                end: perspective::project(
                    &turn.state,
                    query.perspective,
                    &record.meta,
                    AutopilotAvailability::default(),
                ),
                events: turn.events,
            })
            .collect();
        Ok(HistoryPage {
            session: query.session,
            perspective: query.perspective,
            live_revision: record.state.revision,
            turns,
            next_after_turn,
        })
    }

    /// The active unit's deterministic shortlist from its own permitted view.
    pub(crate) async fn candidates(
        &self,
        owner: &str,
        query: CandidatesQuery,
    ) -> Result<Candidates, ApiError> {
        self.require_ready()?;
        let record = self.load(owner, &query.session).await?;
        let Some(active) = record.state.active() else {
            return Err(ApiError(StatusCode::CONFLICT, "No unit is acting"));
        };
        let unit = active.id.clone();
        let revision = record.state.revision;
        let plans = shortlist(&record.state).await?;
        Ok(Candidates {
            decision: format!("D{revision}"),
            session: query.session,
            unit,
            revision,
            plans: plans
                .iter()
                .enumerate()
                .map(|(index, plan)| plan.to_view(index))
                .collect(),
        })
    }

    /// Run a confirmed manual batch.
    pub(crate) async fn command(
        &self,
        owner: &str,
        request: CommandRequest,
        autopilot: AutopilotAvailability,
    ) -> Result<CommandReceipt, ApiError> {
        self.require_ready()?;
        request.validate().map_err(|_| bad_request())?;
        let lock = self.session_lock(&request.session);
        let _guard = lock.lock().await;
        let record = self.load(owner, &request.session).await?;
        let replayed = store::batch_steps(&self.inner.repo, &request.session, &request.request_id)
            .await
            .map_err(storage)?;
        if replayed > 0 {
            return Ok(replay_receipt(
                &record,
                request.perspective,
                replayed,
                autopilot,
            ));
        }
        let manual_allowed = record
            .state
            .unit(&request.unit)
            .is_some_and(|unit| unit.controller == Controller::Manual || !autopilot.available);
        if !manual_allowed {
            return Ok(rejected(
                &record,
                request.perspective,
                RejectionCode::NotYourController,
                autopilot,
            ));
        }
        let run = Run {
            service: self,
            owner,
            session: &request.session,
            batch: &request.request_id,
            unit: &request.unit,
            epoch: request.controller_epoch,
            source: DecisionSource::Manual,
        };
        let outcome = run
            .execute(
                record.state.clone(),
                request.expected_revision,
                &request.commands,
                0,
            )
            .await?;
        Ok(outcome.receipt(&record.meta, request.perspective, autopilot))
    }

    /// Run the active Auto pilot unit's turn from its own perspective.
    pub(crate) async fn autopilot(
        &self,
        owner: &str,
        request: AutopilotRequest,
        autopilot: AutopilotAvailability,
    ) -> Result<CommandReceipt, ApiError> {
        self.require_ready()?;
        let lock = self.session_lock(&request.session);
        let _guard = lock.lock().await;
        let record = self.load(owner, &request.session).await?;
        let replayed = store::batch_steps(&self.inner.repo, &request.session, &request.request_id)
            .await
            .map_err(storage)?;
        if replayed > 0 {
            return Ok(replay_receipt(
                &record,
                request.perspective,
                replayed,
                autopilot,
            ));
        }
        if !autopilot.available {
            return Ok(rejected(
                &record,
                request.perspective,
                RejectionCode::AutopilotUnavailable,
                autopilot,
            ));
        }
        let state = &record.state;
        let code = match state.active() {
            _ if state.status == SessionStatus::Finished => Some(RejectionCode::GameOver),
            _ if state.status == SessionStatus::Paused => Some(RejectionCode::Paused),
            _ if state.revision != request.expected_revision => Some(RejectionCode::StaleRevision),
            _ if state.controller_epoch != request.controller_epoch => {
                Some(RejectionCode::StaleController)
            }
            Some(unit) if unit.controller == Controller::Autopilot => None,
            _ => Some(RejectionCode::NotYourController),
        };
        if let Some(code) = code {
            return Ok(rejected(&record, request.perspective, code, autopilot));
        }
        let unit = state.active_unit.clone().expect("checked active unit");
        let mut run = Run {
            service: self,
            owner,
            session: &request.session,
            batch: &request.request_id,
            unit: &unit,
            epoch: request.controller_epoch,
            source: DecisionSource::Fallback,
        };
        let mut current = state.clone();
        let mut total = Outcome::new(current.clone());
        let mut sources = Vec::new();
        for selection in 0..MAX_SELECTIONS {
            let started = Instant::now();
            let plans = shortlist(&current).await?;
            let planned_ms = started.elapsed().as_millis();
            if plans.is_empty() {
                break;
            }
            // The model only picks among the deterministic shortlist; anything else falls back.
            let (index, source) = self.select(&current, &plans).await;
            run.source = source;
            sources.push(source);
            let Some(plan) = plans.into_iter().nth(index) else {
                break;
            };
            tracing::info!(
                target: "bbk",
                session = %request.session,
                unit = %unit,
                planned_ms,
                steps = plan.commands.len(),
                "Auto pilot plan selected"
            );
            let offset = total.accepted;
            let step = run
                .execute(current.clone(), current.revision, &plan.commands, offset)
                .await?;
            current = step.state.clone();
            total.absorb(step);
            let still_acting = current.status == SessionStatus::Active
                && current.active_unit.as_deref() == Some(unit.as_str());
            if !still_acting || total.rejection.is_some() {
                break;
            }
            if selection + 1 == MAX_SELECTIONS {
                // Never stall a turn: close it after the last allowed selection.
                let offset = total.accepted;
                let end = run
                    .execute(
                        current.clone(),
                        current.revision,
                        &[Command::EndTurn],
                        offset,
                    )
                    .await?;
                current = end.state.clone();
                total.absorb(end);
            }
        }
        total.source = if !sources.is_empty()
            && sources
                .iter()
                .all(|source| *source == DecisionSource::Autopilot)
        {
            DecisionSource::Autopilot
        } else {
            DecisionSource::Fallback
        };
        Ok(total.receipt(&record.meta, request.perspective, autopilot))
    }

    /// Pause: finish nothing new, invalidate outstanding decisions.
    pub(crate) async fn pause(
        &self,
        owner: &str,
        request: ControlRequest,
        autopilot: AutopilotAvailability,
    ) -> Result<SessionView, ApiError> {
        self.control(owner, request, autopilot, true).await
    }

    /// Resume with current AP and statuses, applying controller changes.
    pub(crate) async fn resume(
        &self,
        owner: &str,
        request: ControlRequest,
        autopilot: AutopilotAvailability,
    ) -> Result<SessionView, ApiError> {
        self.control(owner, request, autopilot, false).await
    }

    async fn control(
        &self,
        owner: &str,
        request: ControlRequest,
        autopilot: AutopilotAvailability,
        pause: bool,
    ) -> Result<SessionView, ApiError> {
        self.require_ready()?;
        let lock = self.session_lock(&request.session);
        let _guard = lock.lock().await;
        let record = self.load(owner, &request.session).await?;
        let result = if pause {
            record.state.pause()
        } else {
            record.state.resume(&request.controllers)
        };
        let (state, events) = result.map_err(|code| match code {
            RejectionCode::UnknownUnit => bad_request(),
            _ => ApiError(StatusCode::CONFLICT, "The game is over"),
        })?;
        if !events.is_empty() {
            store::commit_control(
                &self.inner.repo,
                owner,
                &request.session,
                record.state.revision,
                &state,
                &events,
            )
            .await
            .map_err(storage)?;
        }
        Ok(perspective::project(
            &state,
            request.perspective,
            &record.meta,
            autopilot,
        ))
    }
}

/// Stable session ID for one owner's create request, so a retry finds the same game.
fn session_id(owner: &str, request_id: &str) -> String {
    let mut hash = Sha256::new();
    for part in [owner, request_id] {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part.as_bytes());
    }
    let digest = format!("{:x}", hash.finalize());
    format!("bbk-{}", &digest[..24])
}

/// A fresh, unpredictable RNG seed. Recorded in the private state; never reused on replay.
fn fresh_seed(session: &str) -> u64 {
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write(session.as_bytes());
    hasher.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos()),
    );
    hasher.finish()
}

/// Plan on a blocking thread from the active unit's own permitted view.
async fn shortlist(state: &GameState) -> Result<Vec<planner::Plan>, ApiError> {
    let Some(team) = state.active().map(|unit| unit.team) else {
        return Ok(Vec::new());
    };
    let belief = perspective::belief_state(state, team);
    tokio::task::spawn_blocking(move || {
        let rules = Ruleset::for_version(belief.ruleset).unwrap_or(Ruleset::current());
        planner::shortlist(&belief, rules)
    })
    .await
    .map_err(crate::internal)
}

fn replay_receipt(
    record: &store::SessionRecord,
    perspective: Team,
    accepted: usize,
    autopilot: AutopilotAvailability,
) -> CommandReceipt {
    CommandReceipt {
        accepted: u16::try_from(accepted).unwrap_or(u16::MAX),
        revision: record.state.revision,
        rejection: None,
        interrupted: false,
        replayed: true,
        source: DecisionSource::Manual,
        events: Vec::new(),
        view: perspective::project(&record.state, perspective, &record.meta, autopilot),
    }
}

fn rejected(
    record: &store::SessionRecord,
    perspective: Team,
    code: RejectionCode,
    autopilot: AutopilotAvailability,
) -> CommandReceipt {
    CommandReceipt {
        accepted: 0,
        revision: record.state.revision,
        rejection: Some(Rejection::from(code)),
        interrupted: false,
        replayed: false,
        source: DecisionSource::Manual,
        events: Vec::new(),
        view: perspective::project(&record.state, perspective, &record.meta, autopilot),
    }
}

/// The running result of a command batch.
struct Outcome {
    state: GameState,
    accepted: usize,
    rejection: Option<Rejection>,
    interrupted: bool,
    source: DecisionSource,
    events: Vec<EventRecord>,
}

impl Outcome {
    fn new(state: GameState) -> Self {
        Self {
            state,
            accepted: 0,
            rejection: None,
            interrupted: false,
            source: DecisionSource::Manual,
            events: Vec::new(),
        }
    }

    fn absorb(&mut self, other: Outcome) {
        self.state = other.state;
        self.accepted += other.accepted;
        self.rejection = other.rejection;
        self.interrupted |= other.interrupted;
        self.events.extend(other.events);
    }

    fn receipt(
        self,
        meta: &perspective::SessionMeta,
        perspective: Team,
        autopilot: AutopilotAvailability,
    ) -> CommandReceipt {
        CommandReceipt {
            accepted: u16::try_from(self.accepted).unwrap_or(u16::MAX),
            revision: self.state.revision,
            rejection: self.rejection,
            interrupted: self.interrupted,
            replayed: false,
            source: self.source,
            events: self.events,
            view: perspective::project(&self.state, perspective, meta, autopilot),
        }
    }
}

/// One batch run: apply and commit each atomic action in order.
struct Run<'a> {
    service: &'a BbkService,
    owner: &'a str,
    session: &'a str,
    batch: &'a str,
    unit: &'a str,
    epoch: u64,
    source: DecisionSource,
}

impl Run<'_> {
    async fn execute(
        &self,
        mut state: GameState,
        mut expected: u64,
        commands: &[Command],
        offset: usize,
    ) -> Result<Outcome, ApiError> {
        let rules = Ruleset::for_version(state.ruleset).unwrap_or(Ruleset::current());
        let mut outcome = Outcome::new(state.clone());
        outcome.source = self.source;
        for (index, command) in commands.iter().enumerate() {
            let actor = Actor {
                unit: self.unit,
                expected_revision: expected,
                controller_epoch: self.epoch,
                source: self.source,
            };
            let step = match state.apply(rules, &actor, command) {
                Ok(step) => step,
                Err(code) => {
                    outcome.rejection = Some(Rejection::from(code));
                    break;
                }
            };
            let request_id = format!("{}#{}", self.batch, offset + index);
            let committed = store::commit(
                &self.service.inner.repo,
                self.owner,
                &store::Commit {
                    session: self.session,
                    request_id: &request_id,
                    batch: self.batch,
                    unit: self.unit,
                    command: &command.canonical(),
                    source: self.source,
                    before_revision: state.revision,
                    state: &step.state,
                    events: &step.events,
                    closed: step.closed.as_ref(),
                },
            )
            .await;
            match committed {
                Ok(()) => {}
                Err(TxError::Abort(code)) if code == store::STALE => {
                    outcome.rejection = Some(Rejection::from(RejectionCode::StaleRevision));
                    break;
                }
                Err(error) => return Err(storage(error)),
            }
            expected = step.state.revision;
            state = step.state;
            outcome.state = state.clone();
            outcome.accepted += 1;
            outcome.events.extend(step.events);
            let still_acting = state.status == SessionStatus::Active
                && state.active_unit.as_deref() == Some(self.unit);
            if step.interrupted || !still_acting {
                outcome.interrupted = index + 1 < commands.len();
                break;
            }
        }
        Ok(outcome)
    }
}

#[cfg(test)]
mod tests {
    use super::session_id;
    use super::ChoiceFuture;
    use super::PlanChooser;
    use fleetworks_contracts::qa_worker::QaChoiceRequest;

    /// Records each request and answers with a fixed label.
    struct Fixed(&'static str, std::sync::Mutex<Vec<QaChoiceRequest>>);

    impl PlanChooser for Fixed {
        fn choose(&self, request: QaChoiceRequest) -> ChoiceFuture<'_> {
            self.1.lock().unwrap().push(request);
            let label = self.0.to_owned();
            Box::pin(async move { Ok(Some(label)) })
        }
    }

    struct Broken;

    impl PlanChooser for Broken {
        fn choose(&self, _request: QaChoiceRequest) -> ChoiceFuture<'_> {
            Box::pin(async { Err("QA worker is busy".to_owned()) })
        }
    }

    fn board() -> argos_osint_core::bbk::GameState {
        use fleetworks_contracts::bbk::RosterEntry;
        use fleetworks_contracts::bbk::Ruleset;
        use fleetworks_contracts::bbk::UnitKind;
        argos_osint_core::bbk::GameState::new(
            Ruleset::current(),
            &[RosterEntry::new(UnitKind::Knight, true)],
            &[RosterEntry::new(UnitKind::Bomber, false)],
            5,
        )
        .0
    }

    #[tokio::test]
    async fn model_choice_selects_a_shortlisted_plan_and_labels_it_autopilot() {
        let state = board();
        let plans = super::shortlist(&state).await.unwrap();
        assert!(plans.len() >= 2);
        let fixed = std::sync::Arc::new(Fixed("2", std::sync::Mutex::new(Vec::new())));
        let chooser: std::sync::Arc<dyn PlanChooser> = fixed.clone();
        let (index, source) = super::select_plan(Some(chooser), &state, &plans).await;
        assert_eq!(
            (index, source),
            (1, fleetworks_contracts::bbk::DecisionSource::Autopilot)
        );
        let requests = fixed.1.lock().unwrap();
        let request = &requests[0];
        request.validate().unwrap();
        assert_eq!(request.options.len(), plans.len());
        assert_eq!(
            request.request_id,
            format!("D{}_{}", state.revision, state.controller_epoch)
        );
        let active = state.active().unwrap();
        assert!(request.prompt.contains(&active.id));
    }

    #[tokio::test]
    async fn malformed_out_of_range_or_failed_choices_fall_back_to_the_top_plan() {
        let state = board();
        let plans = super::shortlist(&state).await.unwrap();
        for chooser in [
            std::sync::Arc::new(Fixed("9", std::sync::Mutex::new(Vec::new())))
                as std::sync::Arc<dyn PlanChooser>,
            std::sync::Arc::new(Fixed("C2", std::sync::Mutex::new(Vec::new()))),
            std::sync::Arc::new(Broken),
        ] {
            assert_eq!(
                super::select_plan(Some(chooser), &state, &plans).await,
                (0, fleetworks_contracts::bbk::DecisionSource::Fallback)
            );
        }
        assert_eq!(
            super::select_plan(None, &state, &plans).await,
            (0, fleetworks_contracts::bbk::DecisionSource::Fallback),
            "no model attached"
        );
    }

    #[test]
    fn session_ids_are_stable_per_owner_request_and_distinct_across_owners() {
        assert_eq!(session_id("ws-a", "R1"), session_id("ws-a", "R1"));
        assert_ne!(session_id("ws-a", "R1"), session_id("ws-b", "R1"));
        assert!(session_id("ws-a", "R1").starts_with("bbk-"));
        assert_eq!(session_id("ws-a", "R1").len(), 28);
    }
}
