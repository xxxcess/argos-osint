//! BBK app service: transport-neutral handlers over the shared repository.
//!
//! One [`BbkService`] lives in the Embedded companion. It serializes work per session
//! (different sessions progress independently), keeps planning off async worker
//! threads, and commits every atomic action before acknowledging it. Ownership comes
//! from the trusted registered workstation, never from request fields. Manual play,
//! history, replay and Auto pilot operate locally. V4 games re-observe
//! after each primitive selected by the local policy or deterministic planner.

use std::collections::HashMap;
use std::collections::VecDeque;
use std::hash::BuildHasher;
use std::hash::Hasher;
use std::sync::atomic::AtomicU8;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Instant;

use argos_osint_core::bbk::autopilot;
use argos_osint_core::bbk::observed_policy;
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
use fleetworks_contracts::bbk::AutopilotDecision;
use fleetworks_contracts::bbk::AutopilotProgress;
use fleetworks_contracts::bbk::AutopilotProgressEvent;
use fleetworks_contracts::bbk::AutopilotProgressQuery;
use fleetworks_contracts::bbk::AutopilotRequest;
use fleetworks_contracts::bbk::Candidates;
use fleetworks_contracts::bbk::CandidatesQuery;
use fleetworks_contracts::bbk::Command;
use fleetworks_contracts::bbk::CommandReceipt;
use fleetworks_contracts::bbk::CommandRequest;
use fleetworks_contracts::bbk::ControlRequest;
use fleetworks_contracts::bbk::Controller;
use fleetworks_contracts::bbk::DecisionSource;
use fleetworks_contracts::bbk::DecisionStage;
use fleetworks_contracts::bbk::EventRecord;
use fleetworks_contracts::bbk::FallbackReason;
use fleetworks_contracts::bbk::GameMode;
use fleetworks_contracts::bbk::HistoryPage;
use fleetworks_contracts::bbk::HistoryQuery;
use fleetworks_contracts::bbk::PlanView;
use fleetworks_contracts::bbk::PolicyDecision;
use fleetworks_contracts::bbk::Posture;
use fleetworks_contracts::bbk::Rejection;
use fleetworks_contracts::bbk::RejectionCode;
use fleetworks_contracts::bbk::RouteProjection;
use fleetworks_contracts::bbk::Ruleset;
use fleetworks_contracts::bbk::SessionCreateRequest;
use fleetworks_contracts::bbk::SessionQuery;
use fleetworks_contracts::bbk::SessionStatus;
use fleetworks_contracts::bbk::SessionView;
use fleetworks_contracts::bbk::SessionsPage;
use fleetworks_contracts::bbk::SessionsQuery;
use fleetworks_contracts::bbk::StageKind;
use fleetworks_contracts::bbk::StageOption;
use fleetworks_contracts::bbk::Team;
use fleetworks_contracts::bbk::TurnRecord;
use fleetworks_contracts::bbk::AUTOPILOT_RECORD_VERSION;
use fleetworks_contracts::bbk::BBK_APP_ID;
use fleetworks_contracts::bbk::BBK_PLANNER_CAPABILITY;
use fleetworks_contracts::bbk::BBK_PUBLIC_VIEW_CAPABILITY;
use fleetworks_contracts::bbk::BBK_SIMULATION_CAPABILITY;
use fleetworks_contracts::bbk::BBK_SUBTITLE;
use fleetworks_contracts::bbk::BBK_TITLE;
use fleetworks_contracts::bbk::MAX_AUTOPILOT_PLANS;
use fleetworks_contracts::bbk::RULESET_V4;
use sha2::Digest;
use sha2::Sha256;

use crate::ApiError;

mod neural_worker;

use neural_worker::NeuralPolicy;
pub use neural_worker::NeuralPolicyPaths;
use neural_worker::PreparedChoice;

const PHASE_STARTING: u8 = 0;
const PHASE_READY: u8 = 1;
const PHASE_UNAVAILABLE: u8 = 2;
const NEURAL_FEATURE_SCHEMA_VERSION: u16 = 1;

/// Keep recent turns available to a reconnecting client. Durable results live in history.
const RECENT_PROGRESS_TURNS: usize = 32;
/// Allow one new route after a committed reaction or a rejected command.
const LEGACY_MAX_SELECTIONS: usize = 2;

fn not_found() -> ApiError {
    ApiError(StatusCode::NOT_FOUND, "BBK game not found")
}

fn bad_request() -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, "Invalid BBK request")
}

fn require_classic(state: &GameState) -> Result<(), ApiError> {
    if state.is_classic() {
        Ok(())
    } else {
        Err(ApiError(
            StatusCode::CONFLICT,
            "Saved BBK simulations are read-only",
        ))
    }
}

fn unavailable() -> ApiError {
    ApiError(StatusCode::SERVICE_UNAVAILABLE, "BBK is not ready")
}

fn storage(error: TxError) -> ApiError {
    crate::internal(error)
}

/// The Embedded BBK service handle. Cloning shares session locks and progress.
#[derive(Clone)]
pub struct BbkService {
    inner: Arc<Inner>,
}

struct Inner {
    repo: Repository,
    phase: AtomicU8,
    sessions: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    progress: Mutex<VecDeque<(String, Progress)>>,
    neural_policy: Option<NeuralPolicy>,
}

#[derive(Clone)]
struct Progress {
    inner: Arc<Mutex<AutopilotProgress>>,
    unit_perspective: bool,
}

impl Progress {
    fn push(&self, event: AutopilotProgressEvent) {
        self.inner
            .lock()
            .expect("BBK progress lock is never poisoned")
            .events
            .push(event);
    }

    fn read(&self, query: &AutopilotProgressQuery) -> Option<AutopilotProgress> {
        let progress = self
            .inner
            .lock()
            .expect("BBK progress lock is never poisoned");
        if progress.session != query.session || progress.revision != query.revision {
            return None;
        }
        let mut progress = progress.clone();
        if progress.team != query.perspective {
            for event in &mut progress.events {
                match event {
                    AutopilotProgressEvent::Posture { stage } => *stage = None,
                    AutopilotProgressEvent::Route { decision } => *decision = None,
                    AutopilotProgressEvent::Observe { view } => *view = None,
                    AutopilotProgressEvent::Execute { events, .. } if self.unit_perspective => {
                        events.clear();
                    }
                    AutopilotProgressEvent::Published { rejection, .. }
                        if self.unit_perspective =>
                    {
                        *rejection = None;
                    }
                    AutopilotProgressEvent::Execute { .. }
                    | AutopilotProgressEvent::Published { .. } => {}
                }
            }
        }
        Some(progress)
    }
}

impl BbkService {
    /// Start with the deterministic planner.
    #[must_use]
    pub fn new(repo: Repository) -> Self {
        Self::with_optional_policy(repo, None)
    }

    /// Start with an explicitly installed local model pack for simulation games.
    /// The model is validated on first use and falls back to the planner on failure.
    #[must_use]
    pub fn with_neural_policy(repo: Repository, paths: NeuralPolicyPaths) -> Self {
        Self::with_optional_policy(repo, Some(NeuralPolicy::new(paths)))
    }

    fn with_optional_policy(repo: Repository, neural_policy: Option<NeuralPolicy>) -> Self {
        Self {
            inner: Arc::new(Inner {
                repo,
                phase: AtomicU8::new(PHASE_STARTING),
                sessions: Mutex::new(HashMap::new()),
                progress: Mutex::new(VecDeque::new()),
                neural_policy,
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

    /// Stop accepting work. Committed sessions stay available for the next companion.
    pub fn stop(&self) {
        self.inner.phase.store(PHASE_UNAVAILABLE, Ordering::Release);
        if let Some(policy) = &self.inner.neural_policy {
            policy.stop();
        }
    }

    async fn choose_primitive(
        &self,
        session: &str,
        state: &GameState,
        observation: Option<Box<SessionView>>,
    ) -> Option<Selection> {
        let started = Instant::now();
        let unit = state.active()?;
        let observed = perspective::observe(state, &unit.id)?;
        let candidates = observed_policy::candidates(&observed);
        let learned = match &self.inner.neural_policy {
            Some(policy) => {
                policy
                    .choose(session, state.revision, &observed, &candidates)
                    .await
            }
            None => Err(FallbackReason::MissingPolicy),
        };
        let options = candidates
            .into_iter()
            .map(|candidate| DecisionOption {
                plan: planner::Plan {
                    commands: vec![candidate.command],
                    score: candidate.score,
                },
                posture: candidate.posture,
                evidence: None,
                reason: Some(candidate.reason),
            })
            .collect::<Vec<_>>();
        selection(state, observation, &options, learned, started)
    }

    fn begin_progress(
        &self,
        owner: &str,
        state: &GameState,
        meta: &perspective::SessionMeta,
    ) -> Progress {
        let unit = state.active().expect("validated active unit");
        let progress = Progress {
            inner: Arc::new(Mutex::new(AutopilotProgress {
                session: meta.session.clone(),
                revision: state.revision,
                turn: state.turn,
                unit: unit.id.clone(),
                team: unit.team,
                events: vec![AutopilotProgressEvent::Observe {
                    view: Some(Box::new(perspective::project(
                        state,
                        unit.team,
                        meta,
                        self.availability(),
                    ))),
                }],
            })),
            unit_perspective: state.has_unit_observations(),
        };
        let mut latest = self
            .inner
            .progress
            .lock()
            .expect("BBK progress lock is never poisoned");
        latest.push_front((owner.to_owned(), progress.clone()));
        latest.truncate(RECENT_PROGRESS_TURNS);
        progress
    }

    pub(crate) fn autopilot_progress(
        &self,
        owner: &str,
        query: &AutopilotProgressQuery,
    ) -> Result<Option<AutopilotProgress>, ApiError> {
        self.require_ready()?;
        let latest = self
            .inner
            .progress
            .lock()
            .expect("BBK progress lock is never poisoned");
        Ok(latest
            .iter()
            .filter(|(id, _)| id == owner)
            .find_map(|(_, turn)| turn.read(query)))
    }
}

struct Selection {
    record: AutopilotDecision,
    commands: Vec<Command>,
    prepared: Option<PreparedChoice>,
}

struct DecisionOption {
    plan: planner::Plan,
    posture: Posture,
    evidence: Option<autopilot::RouteEvidence>,
    reason: Option<&'static str>,
}

/// Use complete deterministic routes only for the recorded legacy rulesets.
fn decide(state: &GameState, observation: Option<Box<SessionView>>) -> Option<Selection> {
    let started = Instant::now();
    let candidates: Vec<_> = autopilot::candidates(state)
        .into_iter()
        .map(|candidate| DecisionOption {
            plan: candidate.plan,
            posture: candidate.posture,
            evidence: Some(candidate.evidence),
            reason: None,
        })
        .collect();
    selection(
        state,
        observation,
        &candidates,
        Err(FallbackReason::MissingPolicy),
        started,
    )
}

fn selection(
    state: &GameState,
    observation: Option<Box<SessionView>>,
    candidates: &[DecisionOption],
    model: Result<PreparedChoice, FallbackReason>,
    started: Instant,
) -> Option<Selection> {
    let unit = state.active()?;
    let (prepared, fallback) = match model {
        Ok(choice) if choice.index < candidates.len().min(MAX_AUTOPILOT_PLANS) => {
            (Some(choice), None)
        }
        Ok(_) => (None, Some(FallbackReason::Malformed)),
        Err(reason) => (None, Some(reason)),
    };
    let selected_index = prepared.as_ref().map_or(0, |choice| choice.index);
    let source = if prepared.is_some() {
        DecisionSource::Autopilot
    } else {
        DecisionSource::Fallback
    };
    let latency_ms = u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX);
    let mut plans = Vec::new();
    let mut projections = Vec::new();
    let mut route_options = Vec::new();
    let mut posture_options = Vec::new();
    let mut posture_counts = [0; 3];
    for candidate in candidates.iter().take(MAX_AUTOPILOT_PLANS) {
        let posture = candidate.posture;
        let posture_index = match posture {
            Posture::Advance => 0,
            Posture::Retreat => 1,
            Posture::EndTurn => 2,
        };
        posture_counts[posture_index] += 1;
        let choice = match posture {
            Posture::EndTurn => posture.label().to_owned(),
            _ => format!(
                "{}{}",
                posture.route_prefix(),
                posture_counts[posture_index]
            ),
        };
        let summary = candidate.plan.summary();
        let option = StageOption {
            label: choice.clone(),
            summary: summary.clone(),
            planner_score: Some(candidate.plan.score),
            logit_milli: None,
            probability_permille: None,
        };
        if posture_counts[posture_index] == 1 {
            posture_options.push(StageOption {
                label: posture.label().to_owned(),
                ..option.clone()
            });
        }
        if let Some(evidence) = candidate.evidence {
            projections.push(RouteProjection {
                choice: choice.clone(),
                ap_cost: evidence.ap_cost,
                enemy_damage: evidence.enemy_damage,
                ally_damage: evidence.ally_damage,
                incoming_threat: evidence.incoming_threat,
                allied_ghosts: evidence.allied_ghosts,
                enemy_ghosts: evidence.enemy_ghosts,
                raw_score: None,
                features: Vec::new(),
            });
        }
        plans.push(PlanView {
            choice,
            summary,
            commands: candidate.plan.commands.clone(),
            score: candidate.plan.score,
        });
        route_options.push(option);
    }
    let selected = candidates.get(selected_index)?;
    let posture = selected.posture;
    let plan = plans.get(selected_index)?;
    let choice = plan.choice.clone();
    let commands = plan.commands.clone();
    let stage = |kind, choice, options| DecisionStage {
        stage: kind,
        options,
        choice,
        source,
        reason: fallback,
        latency_ms: Some(latency_ms),
        prompt: None,
        raw_label: None,
        wrote: None,
        prompt_tokens: None,
        token_limit: None,
        note: None,
    };
    Some(Selection {
        record: AutopilotDecision {
            v: AUTOPILOT_RECORD_VERSION,
            decision: format!("D{}_{}", state.revision, state.controller_epoch),
            turn: state.turn,
            revision: state.revision,
            unit: unit.id.clone(),
            team: unit.team,
            posture: Some(posture),
            stages: vec![
                stage(
                    StageKind::Posture,
                    posture.label().to_owned(),
                    posture_options,
                ),
                stage(StageKind::Route, choice.clone(), route_options),
            ],
            plans,
            choice: Some(choice),
            source,
            ran: 0,
            cut_short: false,
            hidden: false,
            reason_text: fallback.and(selected.reason).map(str::to_owned),
            reason_missing: None,
            reason_ms: None,
            reason_max_tokens: None,
            policy: Some(PolicyDecision {
                model_version: prepared.as_ref().map(|choice| choice.model_version),
                checksum: prepared.as_ref().map(|choice| choice.checksum.clone()),
                feature_schema: if prepared.is_some() {
                    NEURAL_FEATURE_SCHEMA_VERSION
                } else {
                    0
                },
                ruleset: state.ruleset,
                planner_version: if state.has_unit_observations() {
                    observed_policy::VERSION
                } else {
                    autopilot::PLANNER_VERSION
                },
                latency_ms,
                fallback,
                routes: projections,
                observation,
            }),
        },
        commands,
        prepared,
    })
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

    pub(crate) fn availability(&self) -> AutopilotAvailability {
        match self.phase() {
            AppPhase::Ready => AutopilotAvailability::ready(),
            _ => AutopilotAvailability {
                available: false,
                reason: Some("BBK is not ready".to_owned()),
            },
        }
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
        let mut capabilities = vec![
            BBK_SIMULATION_CAPABILITY.to_owned(),
            BBK_PUBLIC_VIEW_CAPABILITY.to_owned(),
        ];
        if phase == AppPhase::Ready {
            let configured = match &self.inner.neural_policy {
                Some(policy) => policy.configured_pack(),
                None => Some(BBK_PLANNER_CAPABILITY),
            };
            capabilities.extend(configured.map(str::to_owned));
        }
        Ok(AppsStatus {
            apps: vec![AppEntry {
                id: BBK_APP_ID.to_owned(),
                title: BBK_TITLE.to_owned(),
                subtitle: BBK_SUBTITLE.to_owned(),
                capabilities,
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

    /// Start a Classic game. A retried request ID returns the game it already created.
    pub(crate) async fn create(
        &self,
        owner: &str,
        request: SessionCreateRequest,
        autopilot: AutopilotAvailability,
    ) -> Result<SessionView, ApiError> {
        self.require_ready()?;
        let rules = if request.simulation.is_some() {
            &RULESET_V4
        } else {
            Ruleset::current()
        };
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
        if request
            .simulation
            .is_some_and(|config| config.mode != GameMode::Classic)
        {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                "Only Classic BBK games can be started",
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
        let seed = fresh_seed(&session);
        let (state, events) = if let Some(config) = request.simulation {
            GameState::new_with_simulation(&request.p1, &request.p2, seed, config)
        } else {
            GameState::new(rules, &request.p1, &request.p2, seed)
        };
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
        let project = if query.public_view {
            perspective::project_public
        } else {
            perspective::project
        };
        Ok(project(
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
            .map(|turn| {
                if query.public_view {
                    return TurnRecord {
                        turn: turn.turn,
                        unit: (!turn.unit.is_empty()).then_some(turn.unit),
                        controller: turn.controller,
                        source: turn.source,
                        end: perspective::project_public(
                            &turn.state,
                            query.perspective,
                            &record.meta,
                            AutopilotAvailability::default(),
                        ),
                        events: perspective::project_public_events(&turn.events),
                        autopilot: turn
                            .decisions
                            .iter()
                            .map(|decision| decision.project(decision.team.other()))
                            .collect(),
                    };
                }
                let observer = turn
                    .state
                    .unit(&turn.unit)
                    .filter(|unit| unit.team == query.perspective)
                    .map(|unit| unit.id.as_str());
                let end = observer
                    .and_then(|unit| {
                        perspective::project_for_unit(
                            &turn.state,
                            unit,
                            &record.meta,
                            AutopilotAvailability::default(),
                        )
                    })
                    .unwrap_or_else(|| {
                        perspective::project(
                            &turn.state,
                            query.perspective,
                            &record.meta,
                            AutopilotAvailability::default(),
                        )
                    });
                TurnRecord {
                    turn: turn.turn,
                    unit: (!turn.unit.is_empty()).then_some(turn.unit),
                    controller: turn.controller,
                    source: turn.source,
                    end,
                    events: perspective::project_events(&turn.state, observer, &turn.events),
                    autopilot: turn
                        .decisions
                        .iter()
                        .map(|decision| decision.project(query.perspective))
                        .collect(),
                }
            })
            .collect();
        Ok(HistoryPage {
            session: query.session,
            perspective: query.perspective,
            public_view: query.public_view,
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
        require_classic(&record.state)?;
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
        require_classic(&record.state)?;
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
            progress: None,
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
        let replay =
            store::autopilot_replay(&self.inner.repo, &request.session, &request.request_id)
                .await
                .map_err(storage)?;
        if let Some(replay) = replay {
            let mut receipt =
                replay_receipt(&record, request.perspective, replay.accepted, autopilot);
            receipt.source = replay.source;
            receipt.interrupted = replay.decisions.iter().any(|decision| decision.cut_short);
            receipt.autopilot = replay
                .decisions
                .iter()
                .map(|decision| decision.project(request.perspective))
                .collect();
            return Ok(receipt);
        }
        require_classic(&record.state)?;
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
        let progress = self.begin_progress(owner, state, &record.meta);
        let mut run = Run {
            service: self,
            owner,
            session: &request.session,
            batch: &request.request_id,
            unit: &unit,
            epoch: request.controller_epoch,
            source: DecisionSource::Fallback,
            progress: Some(&progress),
        };
        let mut current = state.clone();
        let mut total = Outcome::new(current.clone());
        let mut all_learned = true;
        let unit_perspective = state.has_unit_observations();
        let selection_limit = if unit_perspective {
            observed_policy::MAX_ACTIONS_PER_TURN
        } else {
            LEGACY_MAX_SELECTIONS
        };
        for selection_index in 0..selection_limit {
            let observation = current.active().map(|unit| {
                Box::new(perspective::project(
                    &current,
                    unit.team,
                    &record.meta,
                    self.availability(),
                ))
            });
            if unit_perspective && selection_index > 0 {
                progress.push(AutopilotProgressEvent::Observe {
                    view: observation.clone(),
                });
            }
            let planned = if unit_perspective {
                self.choose_primitive(&request.session, &current, observation)
                    .await
            } else {
                let decision_state = current.clone();
                tokio::task::spawn_blocking(move || decide(&decision_state, observation))
                    .await
                    .map_err(crate::internal)?
            };
            let Some(Selection {
                mut record,
                commands,
                prepared,
            }) = planned
            else {
                break;
            };
            progress.push(AutopilotProgressEvent::Posture {
                stage: record.stage(StageKind::Posture).cloned(),
            });
            progress.push(AutopilotProgressEvent::Route {
                decision: Some(Box::new(record.clone())),
            });
            run.source = record.source;
            let step = run
                .execute(current.clone(), current.revision, &commands, total.accepted)
                .await?;
            record.ran = u16::try_from(step.accepted).unwrap_or(u16::MAX);
            record.cut_short = step.accepted < commands.len();
            if step.accepted > 0 || !unit_perspective {
                all_learned &= record.source == DecisionSource::Autopilot;
                match store::record_decision(&self.inner.repo, &request.session, &record).await {
                    Ok(()) => {
                        if let (Some(policy), Some(choice)) = (&self.inner.neural_policy, &prepared)
                        {
                            policy.commit(choice).await;
                        }
                    }
                    Err(error) => {
                        tracing::warn!(target: "bbk", %error, "Auto pilot decision not recorded");
                    }
                }
            }
            tracing::debug!(
                target: "bbk",
                session = %request.session,
                unit = %unit,
                decision = %record.decision,
                source = ?record.source,
                steps = record.ran,
                interrupted = record.cut_short,
                "Auto pilot applied route"
            );
            total.interrupted |= record.cut_short;
            total.autopilot.push(record);
            current = step.state.clone();
            let rejected_primitive = unit_perspective && step.accepted == 0;
            total.absorb(step);
            if current.status != SessionStatus::Active
                || current.active_unit.as_deref() != Some(unit.as_str())
                || rejected_primitive
                || total
                    .rejection
                    .as_ref()
                    .is_some_and(|r| r.code == RejectionCode::StaleRevision)
            {
                break;
            }
        }
        if current.status == SessionStatus::Active
            && current.active_unit.as_deref() == Some(unit.as_str())
            && !total
                .rejection
                .as_ref()
                .is_some_and(|r| r.code == RejectionCode::StaleRevision)
        {
            run.source = DecisionSource::Fallback;
            let end = run
                .execute(
                    current.clone(),
                    current.revision,
                    &[Command::EndTurn],
                    total.accepted,
                )
                .await?;
            all_learned &= end.accepted == 0;
            total.absorb(end);
        }
        total.source = if total.accepted > 0 && all_learned {
            DecisionSource::Autopilot
        } else {
            DecisionSource::Fallback
        };
        progress.push(AutopilotProgressEvent::Published {
            revision: total.state.revision,
            interrupted: total.interrupted || total.autopilot.iter().any(|choice| choice.cut_short),
            rejection: total.rejection.clone(),
        });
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
        require_classic(&record.state)?;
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
    let Some(unit) = state.active() else {
        return Ok(Vec::new());
    };
    if state.has_unit_observations() {
        return Ok(perspective::observe(state, &unit.id)
            .map(|observation| {
                observed_policy::candidates(&observation)
                    .into_iter()
                    .map(|candidate| planner::Plan {
                        commands: vec![candidate.command],
                        score: candidate.score,
                    })
                    .collect()
            })
            .unwrap_or_default());
    }
    let belief = perspective::belief_state(state, unit.team);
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
        autopilot: Vec::new(),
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
        autopilot: Vec::new(),
    }
}

/// The running result of a command batch.
struct Outcome {
    state: GameState,
    observer: Option<String>,
    accepted: usize,
    rejection: Option<Rejection>,
    interrupted: bool,
    source: DecisionSource,
    events: Vec<EventRecord>,
    /// Auto pilot selections in this run (unprojected).
    autopilot: Vec<AutopilotDecision>,
}

impl Outcome {
    fn new(state: GameState) -> Self {
        Self {
            observer: state.active_unit.clone(),
            state,
            accepted: 0,
            rejection: None,
            interrupted: false,
            source: DecisionSource::Manual,
            events: Vec::new(),
            autopilot: Vec::new(),
        }
    }

    fn absorb(&mut self, other: Outcome) {
        self.state = other.state;
        self.accepted += other.accepted;
        self.rejection = other.rejection;
        self.interrupted |= other.interrupted;
        self.events.extend(other.events);
        self.autopilot.extend(other.autopilot);
    }

    fn receipt(
        self,
        meta: &perspective::SessionMeta,
        perspective: Team,
        autopilot: AutopilotAvailability,
    ) -> CommandReceipt {
        let observer = self
            .observer
            .as_deref()
            .and_then(|id| self.state.unit(id))
            .filter(|unit| unit.team == perspective)
            .map(|unit| unit.id.as_str());
        CommandReceipt {
            accepted: u16::try_from(self.accepted).unwrap_or(u16::MAX),
            revision: self.state.revision,
            rejection: self.rejection,
            interrupted: self.interrupted,
            replayed: false,
            source: self.source,
            events: perspective::project_events(&self.state, observer, &self.events),
            view: perspective::project(&self.state, perspective, meta, autopilot),
            autopilot: self
                .autopilot
                .iter()
                .map(|decision| decision.project(perspective))
                .collect(),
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
    progress: Option<&'a Progress>,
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
            if state.has_unit_observations()
                && state.revision == expected
                && state.status == SessionStatus::Active
                && state.controller_epoch == self.epoch
                && state.active_unit.as_deref() == Some(self.unit)
                && perspective::observe(&state, self.unit)
                    .is_none_or(|view| !observed_policy::observes_target(&view, command))
            {
                outcome.rejection = Some(Rejection::from(RejectionCode::InvalidTarget));
                break;
            }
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
            if let Some(progress) = self.progress {
                progress.push(AutopilotProgressEvent::Execute {
                    revision: state.revision,
                    events: perspective::project_events(&state, Some(self.unit), &step.events),
                });
            }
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
    use super::decide;
    use super::session_id;
    use argos_osint_core::bbk::rules::GameState;
    use fleetworks_contracts::bbk::Command;
    use fleetworks_contracts::bbk::DecisionSource;
    use fleetworks_contracts::bbk::FallbackReason;
    use fleetworks_contracts::bbk::Posture;
    use fleetworks_contracts::bbk::RosterEntry;
    use fleetworks_contracts::bbk::Ruleset;
    use fleetworks_contracts::bbk::StageKind;
    use fleetworks_contracts::bbk::UnitKind;

    #[test]
    fn planner_records_deterministic_selection_without_model_scores() {
        let (state, _) = GameState::new(
            Ruleset::current(),
            &[RosterEntry::new(UnitKind::Knight, true)],
            &[RosterEntry::new(UnitKind::Bomber, true)],
            9,
        );
        let selection = decide(&state, None).expect("a route is always legal");
        assert_eq!(selection.record.source, DecisionSource::Fallback);
        let policy = selection.record.policy.as_ref().unwrap();
        assert_eq!(policy.fallback, Some(FallbackReason::MissingPolicy));
        assert!(policy.checksum.is_none());
        assert!(policy
            .routes
            .iter()
            .all(|route| { route.raw_score.is_none() && route.features.is_empty() }));
        let route = selection.record.stage(StageKind::Route).unwrap();
        assert!(route
            .options
            .iter()
            .any(|option| option.label == Posture::EndTurn.label()));
        assert!(route
            .options
            .iter()
            .all(|option| option.logit_milli.is_none()));
        assert_eq!(selection.commands.last(), Some(&Command::EndTurn));
    }

    #[cfg(feature = "embedded")]
    #[tokio::test]
    async fn saved_control_games_replay_without_allowing_new_turns() {
        use super::store;
        use super::BbkService;
        use super::Run;
        use argos_osint_core::bbk::perspective::SessionMeta;
        use argos_osint_core::storage::open::Target;
        use argos_osint_core::storage::repo::Repository;
        use axum::http::StatusCode;
        use fleetworks_contracts::bbk::AutopilotRequest;
        use fleetworks_contracts::bbk::CommandRequest;
        use fleetworks_contracts::bbk::ControlRequest;
        use fleetworks_contracts::bbk::GameMode;
        use fleetworks_contracts::bbk::HistoryQuery;
        use fleetworks_contracts::bbk::SessionCreateRequest;
        use fleetworks_contracts::bbk::SimulationConfig;
        use fleetworks_contracts::bbk::BBK_PROTOCOL_VERSION;

        let root = tempfile::tempdir().unwrap();
        let repo = Repository::connect(
            &Target::Embedded {
                path: root.path().join("db"),
            },
            "argos",
            "bbk_archived_control",
        )
        .await
        .unwrap();
        let service = BbkService::new(repo.clone());
        assert!(service.start().await);
        let owner = "ws-a";
        let availability = service.availability();
        let create = SessionCreateRequest {
            request_id: "classic".into(),
            name: None,
            p1: vec![RosterEntry::new(UnitKind::Knight, false)],
            p2: vec![RosterEntry::new(UnitKind::Bomber, false)],
            simulation: Some(SimulationConfig::default()),
        };
        let classic = service
            .create(owner, create.clone(), availability.clone())
            .await
            .unwrap();
        let config = SimulationConfig {
            mode: GameMode::Control,
            initial_hour: 22,
        };
        let old_create = SessionCreateRequest {
            request_id: "old-control".into(),
            simulation: Some(config),
            ..create
        };
        let session = session_id(owner, &old_create.request_id);
        let meta = SessionMeta {
            session: session.clone(),
            name: "Saved control game".into(),
            created_at: "2026-12-05T15:30:00Z".into(),
        };
        let (state, events) =
            GameState::new_with_simulation(&old_create.p1, &old_create.p2, 9, config);
        store::create(&repo, owner, &meta, &state, &events)
            .await
            .unwrap();
        let unit = state.active().unwrap();
        let original = CommandRequest {
            v: BBK_PROTOCOL_VERSION,
            session: session.clone(),
            perspective: unit.team,
            unit: unit.id.clone(),
            expected_revision: state.revision,
            request_id: "prior-turn".into(),
            controller_epoch: state.controller_epoch,
            commands: vec![Command::EndTurn],
        };
        let run = Run {
            service: &service,
            owner,
            session: &session,
            batch: &original.request_id,
            unit: &original.unit,
            epoch: original.controller_epoch,
            source: DecisionSource::Manual,
            progress: None,
        };
        let committed = run
            .execute(state, original.expected_revision, &original.commands, 0)
            .await
            .unwrap();
        assert_eq!(committed.accepted, 1);

        let recovered = service
            .create(owner, old_create, availability.clone())
            .await
            .unwrap();
        assert_eq!(recovered.environment.unwrap().mode, GameMode::Control);
        assert_eq!(
            service.apps(owner).await.unwrap().apps[0].resume_session,
            Some(classic.session)
        );
        let replay = service
            .command(owner, original, availability.clone())
            .await
            .unwrap();
        assert!(replay.replayed);
        assert_eq!(replay.revision, committed.state.revision);

        let active = committed.state.active().unwrap();
        let command = CommandRequest {
            v: BBK_PROTOCOL_VERSION,
            session: session.clone(),
            perspective: active.team,
            unit: active.id.clone(),
            expected_revision: committed.state.revision,
            request_id: "new-turn".into(),
            controller_epoch: committed.state.controller_epoch,
            commands: vec![Command::EndTurn],
        };
        let autopilot = AutopilotRequest {
            session: session.clone(),
            perspective: command.perspective,
            expected_revision: command.expected_revision,
            request_id: "new-autopilot".into(),
            controller_epoch: command.controller_epoch,
        };
        let pause = ControlRequest {
            session: session.clone(),
            perspective: command.perspective,
            request_id: "new-pause".into(),
            controllers: Vec::new(),
        };
        let resume = ControlRequest {
            request_id: "new-resume".into(),
            ..pause.clone()
        };
        for error in [
            service
                .command(owner, command, availability.clone())
                .await
                .unwrap_err(),
            service
                .autopilot(owner, autopilot, availability.clone())
                .await
                .unwrap_err(),
            service
                .pause(owner, pause, availability.clone())
                .await
                .unwrap_err(),
            service
                .resume(owner, resume, availability)
                .await
                .unwrap_err(),
        ] {
            assert_eq!(error.0, StatusCode::CONFLICT);
        }
        let playback = service
            .history(
                owner,
                HistoryQuery {
                    session: session.clone(),
                    perspective: active.team,
                    public_view: false,
                    after_turn: None,
                    limit: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(playback.turns.len(), 2);
        assert_eq!(
            service.load(owner, &session).await.unwrap().state,
            committed.state
        );
    }

    #[cfg(feature = "embedded")]
    #[tokio::test]
    async fn independent_turn_commits_and_publishes_with_owner_and_perspective_scoping() {
        use fleetworks_contracts::bbk::AutopilotProgressEvent;
        use fleetworks_contracts::bbk::AutopilotProgressQuery;
        use fleetworks_contracts::bbk::AutopilotRequest;
        use fleetworks_contracts::bbk::HistoryQuery;
        use fleetworks_contracts::bbk::SessionCreateRequest;
        let root = tempfile::tempdir().unwrap();
        let repo = argos_osint_core::storage::repo::Repository::connect(
            &argos_osint_core::storage::open::Target::Embedded {
                path: root.path().join("db"),
            },
            "argos",
            "bbk_policy",
        )
        .await
        .unwrap();
        let service = super::BbkService::new(repo.clone());
        assert!(service.start().await);
        assert!(service.availability().available);
        let view = service
            .create(
                "ws-a",
                SessionCreateRequest {
                    request_id: "create-1".into(),
                    name: None,
                    p1: vec![RosterEntry::new(UnitKind::Knight, true)],
                    p2: vec![RosterEntry::new(UnitKind::Banner, true)],
                    simulation: None,
                },
                service.availability(),
            )
            .await
            .unwrap();
        let team = view.active().unwrap().team;
        let request = AutopilotRequest {
            session: view.session.clone(),
            perspective: team,
            expected_revision: view.revision,
            request_id: "auto-1".into(),
            controller_epoch: view.controller_epoch,
        };
        let receipt = service
            .autopilot("ws-a", request.clone(), service.availability())
            .await
            .unwrap();
        assert!(receipt.accepted > 0);
        assert_eq!(receipt.source, DecisionSource::Fallback);
        let first = receipt.autopilot.first().unwrap();
        assert_eq!(
            first.policy.as_ref().unwrap().fallback,
            Some(FallbackReason::MissingPolicy)
        );
        // Recreate the service to recover from storage without its live progress cache.
        let reopened = super::BbkService::new(repo);
        assert!(reopened.start().await);
        let replay = reopened
            .autopilot("ws-a", request.clone(), reopened.availability())
            .await
            .unwrap();
        assert_eq!(replay.revision, receipt.revision);
        assert!(replay.replayed);
        assert_eq!(replay.accepted, receipt.accepted);
        assert_eq!(replay.source, receipt.source);
        assert_eq!(replay.autopilot, receipt.autopilot);
        let opponent_replay = reopened
            .autopilot(
                "ws-a",
                AutopilotRequest {
                    perspective: team.other(),
                    ..request
                },
                reopened.availability(),
            )
            .await
            .unwrap();
        assert_eq!(
            opponent_replay.autopilot,
            receipt
                .autopilot
                .iter()
                .map(|decision| decision.project(team.other()))
                .collect::<Vec<_>>()
        );

        let query = AutopilotProgressQuery {
            session: view.session.clone(),
            perspective: team,
            revision: view.revision,
        };
        assert!(service
            .autopilot_progress("ws-b", &query)
            .unwrap()
            .is_none());
        let progress = service.autopilot_progress("ws-a", &query).unwrap().unwrap();
        assert!(matches!(
            progress.events.first(),
            Some(AutopilotProgressEvent::Observe { view: Some(_) })
        ));
        assert!(matches!(
            progress.events.get(1),
            Some(AutopilotProgressEvent::Posture { stage: Some(_) })
        ));
        assert!(matches!(
            progress.events.get(2),
            Some(AutopilotProgressEvent::Route { decision: Some(_) })
        ));
        let committed = progress
            .events
            .iter()
            .filter_map(|event| match event {
                AutopilotProgressEvent::Execute { events, .. } => Some(events.as_slice()),
                _ => None,
            })
            .flatten()
            .cloned()
            .collect::<Vec<_>>();
        assert_eq!(receipt.events, committed);
        assert!(
            matches!(progress.events.last(), Some(AutopilotProgressEvent::Published { revision, .. }) if *revision == receipt.revision)
        );
        let other = AutopilotProgressQuery {
            perspective: team.other(),
            ..query
        };
        let hidden = service.autopilot_progress("ws-a", &other).unwrap().unwrap();
        assert!(matches!(
            hidden.events.first(),
            Some(AutopilotProgressEvent::Observe { view: None })
        ));
        assert!(matches!(
            hidden.events.get(1),
            Some(AutopilotProgressEvent::Posture { stage: None })
        ));
        assert!(matches!(
            hidden.events.get(2),
            Some(AutopilotProgressEvent::Route { decision: None })
        ));

        for perspective in [team, team.other()] {
            let history = service
                .history(
                    "ws-a",
                    HistoryQuery {
                        session: view.session.clone(),
                        perspective,
                        public_view: false,
                        after_turn: None,
                        limit: None,
                    },
                )
                .await
                .unwrap();
            let decision = history
                .turns
                .iter()
                .flat_map(|turn| &turn.autopilot)
                .next()
                .unwrap();
            assert_eq!(decision, &first.project(perspective));
        }
    }

    #[cfg(feature = "embedded")]
    #[tokio::test]
    async fn simulation_autopilot_records_projected_primitives_and_reobserves() {
        use argos_osint_core::bbk::observed_policy;
        use argos_osint_core::bbk::perspective;
        use fleetworks_contracts::bbk::AutopilotProgressEvent;
        use fleetworks_contracts::bbk::AutopilotProgressQuery;
        use fleetworks_contracts::bbk::AutopilotRequest;
        use fleetworks_contracts::bbk::HistoryQuery;
        use fleetworks_contracts::bbk::SessionCreateRequest;
        use fleetworks_contracts::bbk::SessionQuery;
        use fleetworks_contracts::bbk::SimulationConfig;
        use fleetworks_contracts::bbk::Team;

        let root = tempfile::tempdir().unwrap();
        let repo = argos_osint_core::storage::repo::Repository::connect(
            &argos_osint_core::storage::open::Target::Embedded {
                path: root.path().join("db"),
            },
            "argos",
            "bbk_observed_policy",
        )
        .await
        .unwrap();
        let service = super::BbkService::new(repo);
        assert!(service.start().await);
        let view = service
            .create(
                "ws-a",
                SessionCreateRequest {
                    request_id: "simulation".into(),
                    name: None,
                    p1: vec![RosterEntry::new(UnitKind::Knight, true)],
                    p2: vec![RosterEntry::new(UnitKind::Knight, true)],
                    simulation: Some(SimulationConfig::default()),
                },
                service.availability(),
            )
            .await
            .unwrap();
        let state = service.load("ws-a", &view.session).await.unwrap().state;
        let unit = state.active().unwrap();
        let team = unit.team;
        let observed = perspective::observe(&state, &unit.id).unwrap();
        let expected = &observed_policy::candidates(&observed)[0].command;
        let request = AutopilotRequest {
            session: view.session.clone(),
            perspective: team,
            expected_revision: view.revision,
            request_id: "observed-turn".into(),
            controller_epoch: view.controller_epoch,
        };
        let receipt = service
            .autopilot("ws-a", request, service.availability())
            .await
            .unwrap();
        assert!(receipt.accepted > 1, "the open game has room to explore");
        assert_eq!(receipt.source, DecisionSource::Fallback);
        assert_eq!(
            receipt.autopilot[0].chosen().unwrap().commands.as_slice(),
            std::slice::from_ref(expected)
        );
        assert!(receipt.autopilot.iter().all(|decision| {
            decision.ran == 1 && decision.plans.iter().all(|plan| plan.commands.len() == 1)
        }));

        let query = SessionQuery {
            session: view.session.clone(),
            perspective: Team::P1,
            public_view: true,
        };
        let public = service
            .view("ws-a", query.clone(), service.availability())
            .await
            .expect("owner's Public board");
        assert!(public.public_view);
        assert_eq!(public.revision, receipt.revision);
        assert!(public.units.iter().any(|unit| unit.team == Team::P1));
        assert!(public.units.iter().any(|unit| unit.team == Team::P2));
        assert!(public.bombs.is_empty());
        let environment = public.environment.expect("public terrain and clock");
        assert!(environment.observer.is_none());
        assert!(environment.visible_cells.is_empty());
        assert!(environment.known_cells.is_empty());
        assert!(environment.last_seen.is_empty());
        assert!(environment.last_seen_bombs.is_empty());
        assert_eq!(
            service
                .view("ws-b", query, service.availability())
                .await
                .unwrap_err()
                .0,
            axum::http::StatusCode::NOT_FOUND
        );
        let history = HistoryQuery {
            session: view.session.clone(),
            perspective: Team::P1,
            public_view: true,
            after_turn: None,
            limit: None,
        };
        let public = service.history("ws-a", history.clone()).await.unwrap();
        assert!(public.public_view);
        assert!(public.turns.iter().all(|turn| {
            turn.end.public_view
                && turn.end.bombs.is_empty()
                && turn.end.units.iter().any(|unit| unit.team == Team::P1)
                && turn.end.units.iter().any(|unit| unit.team == Team::P2)
        }));
        let decision = public
            .turns
            .iter()
            .flat_map(|turn| &turn.autopilot)
            .next()
            .expect("public identity for a recorded decision");
        assert_eq!(decision, &receipt.autopilot[0].project(team.other()));
        assert_eq!(
            service.history("ws-b", history).await.unwrap_err().0,
            axum::http::StatusCode::NOT_FOUND
        );

        let query = AutopilotProgressQuery {
            session: view.session,
            perspective: team,
            revision: view.revision,
        };
        let progress = service.autopilot_progress("ws-a", &query).unwrap().unwrap();
        let mut last_revision = 0;
        let mut observed_frames = 0;
        for event in progress.events {
            if let AutopilotProgressEvent::Observe { view: Some(view) } = event {
                assert!(view.revision > last_revision);
                assert_eq!(
                    view.environment.unwrap().observer.as_deref(),
                    Some(unit.id.as_str())
                );
                last_revision = view.revision;
                observed_frames += 1;
            }
        }
        assert_eq!(observed_frames, receipt.autopilot.len());
        let other = AutopilotProgressQuery {
            perspective: team.other(),
            ..query
        };
        let progress = service.autopilot_progress("ws-a", &other).unwrap().unwrap();
        assert!(progress.events.iter().all(|event| match event {
            AutopilotProgressEvent::Observe { view } => view.is_none(),
            AutopilotProgressEvent::Route { decision } => decision.is_none(),
            AutopilotProgressEvent::Posture { stage } => stage.is_none(),
            AutopilotProgressEvent::Execute { events, .. } => events.is_empty(),
            AutopilotProgressEvent::Published { .. } => true,
        }));
    }

    #[cfg(all(feature = "embedded", unix))]
    #[tokio::test]
    async fn corrupt_policy_falls_back_and_saved_replays_survive_model_restore() {
        use super::BbkService;
        use argos_osint_core::storage::open::Target;
        use argos_osint_core::storage::repo::Repository;
        use fleetworks_contracts::bbk::AutopilotRequest;
        use fleetworks_contracts::bbk::CommandReceipt;
        use fleetworks_contracts::bbk::HistoryQuery;
        use fleetworks_contracts::bbk::SessionCreateRequest;
        use fleetworks_contracts::bbk::SimulationConfig;
        use sha2::Digest as _;
        use sha2::Sha256;

        async fn play(
            service: &BbkService,
            session_request: &str,
        ) -> (AutopilotRequest, CommandReceipt) {
            let view = service
                .create(
                    "ws-a",
                    SessionCreateRequest {
                        request_id: session_request.into(),
                        name: None,
                        p1: vec![RosterEntry::new(UnitKind::Knight, true)],
                        p2: vec![RosterEntry::new(UnitKind::Knight, true)],
                        simulation: Some(SimulationConfig::default()),
                    },
                    service.availability(),
                )
                .await
                .unwrap();
            let request = AutopilotRequest {
                session: view.session,
                perspective: view.first_team,
                expected_revision: view.revision,
                request_id: "chosen-turn".into(),
                controller_epoch: view.controller_epoch,
            };
            let receipt = service
                .autopilot("ws-a", request.clone(), service.availability())
                .await
                .unwrap();
            (request, receipt)
        }

        let root = tempfile::tempdir().unwrap();
        let target = Target::Embedded {
            path: root.path().join("db"),
        };
        let repo = Repository::connect(&target, "argos", "bbk_neural_policy")
            .await
            .unwrap();
        // With only its own Knight in sight, END_TURN precedes all MOVE options
        // on the canonical wire even when a move ranks first in the planner.
        let paths = super::neural_worker::fake_policy_paths(root.path(), r#"{"selected":0}"#);
        let service = BbkService::with_neural_policy(repo.clone(), paths.clone());
        assert!(service.start().await);
        let (learned_request, learned) = play(&service, "learned-simulation").await;
        assert_eq!(learned.accepted, 1);
        assert_eq!(learned.source, DecisionSource::Autopilot);
        assert_eq!(
            learned.autopilot[0].chosen().unwrap().commands,
            [Command::EndTurn]
        );
        let provenance = learned.autopilot[0].policy.as_ref().unwrap();
        assert_eq!(provenance.model_version, Some(1));
        let initial_checksum = format!(
            "{:x}",
            Sha256::digest(std::fs::read(&paths.checkpoint).unwrap())
        );
        assert_eq!(
            provenance.checksum.as_deref(),
            Some(initial_checksum.as_str())
        );
        assert!(provenance.fallback.is_none());
        service.stop();
        drop(service);

        // An empty checkpoint fails runtime validation before the fake worker can start.
        std::fs::write(&paths.checkpoint, b"").unwrap();
        let service = BbkService::with_neural_policy(repo, paths.clone());
        assert!(service.start().await);
        let (fallback_request, fallback) = play(&service, "corrupt-simulation").await;
        assert!(fallback.accepted > 0);
        assert_eq!(fallback.source, DecisionSource::Fallback);
        assert!(!fallback.autopilot.is_empty());
        for decision in &fallback.autopilot {
            assert_eq!(decision.source, DecisionSource::Fallback);
            let policy = decision.policy.as_ref().unwrap();
            assert_eq!(policy.fallback, Some(FallbackReason::InvalidPolicy));
            assert_eq!(policy.model_version, None);
            assert_eq!(policy.checksum, None);
        }
        let history_query = HistoryQuery {
            session: fallback_request.session.clone(),
            perspective: fallback_request.perspective,
            public_view: false,
            after_turn: None,
            limit: None,
        };
        let saved = service
            .history("ws-a", history_query.clone())
            .await
            .unwrap();
        let last = saved.turns.last().unwrap();
        assert_eq!(last.source, DecisionSource::Fallback);
        assert_eq!(last.autopilot, fallback.autopilot);
        service.stop();
        drop(service);

        let repo = Repository::connect(&target, "argos", "bbk_neural_policy")
            .await
            .unwrap();
        let reopened = BbkService::with_neural_policy(repo.clone(), paths.clone());
        assert!(reopened.start().await);
        assert_eq!(
            reopened.history("ws-a", history_query).await.unwrap(),
            saved
        );
        for (request, original) in [(learned_request, learned), (fallback_request, fallback)] {
            let replay = reopened
                .autopilot("ws-a", request, reopened.availability())
                .await
                .unwrap();
            assert!(replay.replayed);
            assert_eq!(replay.accepted, original.accepted);
            assert_eq!(replay.source, original.source);
            assert_eq!(replay.revision, original.revision);
            assert_eq!(replay.autopilot, original.autopilot);
        }
        reopened.stop();

        let restored_weights = b"restored local test checkpoint";
        std::fs::write(&paths.checkpoint, restored_weights).unwrap();
        let restored_checksum = format!("{:x}", Sha256::digest(restored_weights));
        assert_ne!(initial_checksum, restored_checksum);
        let service = BbkService::with_neural_policy(repo, paths);
        assert!(service.start().await);
        let (_, restored) = play(&service, "restored-simulation").await;
        assert_eq!(restored.source, DecisionSource::Autopilot);
        let provenance = restored.autopilot[0].policy.as_ref().unwrap();
        assert_eq!(
            provenance.checksum.as_deref(),
            Some(restored_checksum.as_str())
        );
        assert!(provenance.fallback.is_none());
    }

    #[test]
    fn session_ids_are_stable_per_owner_request_and_distinct_across_owners() {
        assert_eq!(session_id("ws-a", "R1"), session_id("ws-a", "R1"));
        assert_ne!(session_id("ws-a", "R1"), session_id("ws-b", "R1"));
        assert!(session_id("ws-a", "R1").starts_with("bbk-"));
        assert_eq!(session_id("ws-a", "R1").len(), 28);
    }
}
