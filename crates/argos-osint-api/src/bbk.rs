//! BBK app service: transport-neutral handlers over the shared repository.
//!
//! One [`BbkService`] lives in the Embedded companion. It serializes work per session
//! (different sessions progress independently), keeps planning off async worker
//! threads, and commits every atomic action before acknowledging it. Ownership comes
//! from the trusted registered workstation, never from request fields. Manual play,
//! history, replay and Auto pilot operate locally. Auto pilot falls back to the
//! deterministic planner whenever the BBK policy cannot score routes.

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
use argos_osint_core::bbk::perspective;
use argos_osint_core::bbk::planner;
use argos_osint_core::bbk::policy::Policy;
use argos_osint_core::bbk::policy::FEATURE_SCHEMA_VERSION;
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
use fleetworks_contracts::bbk::BBK_SUBTITLE;
use fleetworks_contracts::bbk::BBK_TITLE;
use fleetworks_contracts::bbk::MAX_AUTOPILOT_PLANS;
use sha2::Digest;
use sha2::Sha256;

use crate::ApiError;

const PHASE_STARTING: u8 = 0;
const PHASE_READY: u8 = 1;
const PHASE_UNAVAILABLE: u8 = 2;

/// Keep recent turns available to a reconnecting client. Durable results live in history.
const RECENT_PROGRESS_TURNS: usize = 32;
/// Allow one new route after a committed reaction or a rejected command.
const MAX_SELECTIONS: usize = 2;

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

/// The Embedded BBK service handle. Cloning shares the sessions and loaded model.
#[derive(Clone)]
pub struct BbkService {
    inner: Arc<Inner>,
}

struct Inner {
    repo: Repository,
    phase: AtomicU8,
    sessions: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    policy: Result<Arc<Policy>, FallbackReason>,
    progress: Mutex<VecDeque<(String, Progress)>>,
}

#[derive(Clone)]
struct Progress(Arc<Mutex<AutopilotProgress>>);

impl Progress {
    fn push(&self, event: AutopilotProgressEvent) {
        self.0
            .lock()
            .expect("BBK progress lock is never poisoned")
            .events
            .push(event);
    }

    fn read(&self, query: &AutopilotProgressQuery) -> Option<AutopilotProgress> {
        let progress = self.0.lock().expect("BBK progress lock is never poisoned");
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
                    AutopilotProgressEvent::Execute { .. }
                    | AutopilotProgressEvent::Published { .. } => {}
                }
            }
        }
        Some(progress)
    }
}

impl BbkService {
    /// Start with the deterministic planner. Useful when no policy candidate has been installed.
    #[must_use]
    pub fn new(repo: Repository) -> Self {
        Self::with_policy(repo, Err(FallbackReason::MissingPolicy))
    }

    /// Share one immutable model (or its load failure) across all local games.
    #[must_use]
    pub fn with_policy(repo: Repository, policy: Result<Policy, FallbackReason>) -> Self {
        Self {
            inner: Arc::new(Inner {
                repo,
                phase: AtomicU8::new(PHASE_STARTING),
                sessions: Mutex::new(HashMap::new()),
                policy: policy.map(Arc::new),
                progress: Mutex::new(VecDeque::new()),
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
    }

    fn begin_progress(
        &self,
        owner: &str,
        state: &GameState,
        meta: &perspective::SessionMeta,
    ) -> Progress {
        let unit = state.active().expect("validated active unit");
        let progress = Progress(Arc::new(Mutex::new(AutopilotProgress {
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
        })));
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
}

/// Rank complete routes together and use each posture's best route for its ranking.
fn decide(
    state: &GameState,
    policy: Result<Arc<Policy>, FallbackReason>,
    observation: Option<Box<SessionView>>,
) -> Option<Selection> {
    let unit = state.active()?;
    let started = Instant::now();
    let candidates = autopilot::candidates(state);
    let policy = policy.and_then(|policy| {
        if policy.supports(state.ruleset) {
            Ok(policy)
        } else {
            Err(FallbackReason::IncompatiblePolicy)
        }
    });
    let mut ranked = autopilot::rank(&candidates, policy.as_deref().ok());
    let mut fallback = policy.as_ref().err().copied();
    if fallback.is_none() && ranked.iter().any(|route| route.score.is_none()) {
        fallback = Some(FallbackReason::InvalidPolicy);
        ranked = autopilot::rank(&candidates, None);
    }
    let source = if fallback.is_some() {
        DecisionSource::Fallback
    } else {
        DecisionSource::Autopilot
    };
    let latency_ms = u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX);
    let mut plans = Vec::new();
    let mut projections = Vec::new();
    let mut route_options = Vec::new();
    let mut posture_options = Vec::new();
    let mut posture_counts = [0; 3];
    for scored in ranked.iter().take(MAX_AUTOPILOT_PLANS) {
        let candidate = &candidates[scored.index];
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
            logit_milli: scored.score.map(|score| (score * 1000.0).round() as i32),
            probability_permille: None,
        };
        if posture_counts[posture_index] == 1 {
            posture_options.push(StageOption {
                label: posture.label().to_owned(),
                ..option.clone()
            });
        }
        let evidence = &candidate.evidence;
        projections.push(RouteProjection {
            choice: choice.clone(),
            ap_cost: evidence.ap_cost,
            enemy_damage: evidence.enemy_damage,
            ally_damage: evidence.ally_damage,
            incoming_threat: evidence.incoming_threat,
            allied_ghosts: evidence.allied_ghosts,
            enemy_ghosts: evidence.enemy_ghosts,
            raw_score: scored.score.map(|score| score.to_string()),
            features: candidate.features.iter().map(ToString::to_string).collect(),
        });
        plans.push(PlanView {
            choice,
            summary,
            commands: candidate.plan.commands.clone(),
            score: candidate.plan.score,
        });
        route_options.push(option);
    }
    let selected = ranked.first()?;
    let posture = candidates[selected.index].posture;
    let choice = plans.first()?.choice.clone();
    let commands = plans.first()?.commands.clone();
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
            reason_text: None,
            reason_missing: None,
            reason_ms: None,
            reason_max_tokens: None,
            policy: Some(PolicyDecision {
                model_version: policy.as_ref().ok().map(|policy| policy.version()),
                checksum: policy
                    .as_ref()
                    .ok()
                    .map(|policy| policy.checksum().to_owned()),
                feature_schema: FEATURE_SCHEMA_VERSION,
                ruleset: state.ruleset,
                planner_version: autopilot::PLANNER_VERSION,
                latency_ms,
                fallback,
                routes: projections,
                observation,
            }),
        },
        commands,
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
                autopilot: turn
                    .decisions
                    .iter()
                    .map(|decision| decision.project(query.perspective))
                    .collect(),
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
        let mut all_policy = true;
        for _ in 0..MAX_SELECTIONS {
            let decision_state = current.clone();
            let policy = self.inner.policy.clone();
            let observation = current.active().map(|unit| {
                Box::new(perspective::project(
                    &current,
                    unit.team,
                    &record.meta,
                    self.availability(),
                ))
            });
            let planned =
                tokio::task::spawn_blocking(move || decide(&decision_state, policy, observation))
                    .await
                    .map_err(crate::internal)?;
            let Some(Selection {
                mut record,
                commands,
            }) = planned
            else {
                all_policy = false;
                break;
            };
            run.source = record.source;
            all_policy &= record.source == DecisionSource::Autopilot;
            progress.push(AutopilotProgressEvent::Posture {
                stage: record.stage(StageKind::Posture).cloned(),
            });
            progress.push(AutopilotProgressEvent::Route {
                decision: Some(Box::new(record.clone())),
            });
            let step = run
                .execute(current.clone(), current.revision, &commands, total.accepted)
                .await?;
            record.ran = u16::try_from(step.accepted).unwrap_or(u16::MAX);
            record.cut_short = step.accepted < commands.len();
            if let Err(error) =
                store::record_decision(&self.inner.repo, &request.session, &record).await
            {
                tracing::warn!(target: "bbk", %error, "Auto pilot decision not recorded");
            }
            tracing::info!(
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
            total.absorb(step);
            if current.status != SessionStatus::Active
                || current.active_unit.as_deref() != Some(unit.as_str())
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
            all_policy = false;
            total.absorb(end);
        }
        total.source = if all_policy && !total.autopilot.is_empty() {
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
        CommandReceipt {
            accepted: u16::try_from(self.accepted).unwrap_or(u16::MAX),
            revision: self.state.revision,
            rejection: self.rejection,
            interrupted: self.interrupted,
            replayed: false,
            source: self.source,
            events: self.events,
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
                    events: step.events.clone(),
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
    use argos_osint_core::bbk::policy::Policy;
    use argos_osint_core::bbk::policy::PARAMETERS;
    use argos_osint_core::bbk::rules::GameState;
    use fleetworks_contracts::bbk::Command;
    use fleetworks_contracts::bbk::DecisionSource;
    use fleetworks_contracts::bbk::FallbackReason;
    use fleetworks_contracts::bbk::Posture;
    use fleetworks_contracts::bbk::RosterEntry;
    use fleetworks_contracts::bbk::Ruleset;
    use fleetworks_contracts::bbk::StageKind;
    use fleetworks_contracts::bbk::UnitKind;
    use std::sync::Arc;

    #[test]
    fn ranks_all_legal_routes_and_distinguishes_policy_from_fallback() {
        let (state, _) = GameState::new(
            Ruleset::current(),
            &[RosterEntry::new(UnitKind::Knight, true)],
            &[RosterEntry::new(UnitKind::Bomber, true)],
            9,
        );
        let mut weights = vec![0.0; PARAMETERS];
        let expected = 0.314_159_27_f32;
        weights[PARAMETERS - 1] = expected;
        let model = Arc::new(Policy::from_parameters(&weights).unwrap());
        let scored = decide(&state, Ok(Arc::clone(&model)), None).expect("a route is always legal");
        assert_eq!(scored.record.source, DecisionSource::Autopilot);
        let policy = scored.record.policy.as_ref().unwrap();
        assert_eq!(policy.checksum.as_deref(), Some(model.checksum()));
        assert!(policy.fallback.is_none());
        assert!(policy.routes.iter().all(|route| {
            route
                .raw_score
                .as_deref()
                .and_then(|score| score.parse::<f32>().ok())
                == Some(expected)
                && route.features.len() == 256
        }));
        let route = scored.record.stage(StageKind::Route).unwrap();
        assert!(route
            .options
            .iter()
            .any(|option| option.label == Posture::EndTurn.label()));
        assert!(
            route
                .options
                .iter()
                .all(|option| option.logit_milli == Some(314)
                    && option.probability_permille.is_none())
        );
        assert_eq!(scored.commands.last(), Some(&Command::EndTurn));

        let fallback = decide(&state, Err(FallbackReason::MissingPolicy), None).unwrap();
        assert_eq!(fallback.record.source, DecisionSource::Fallback);
        assert_eq!(
            fallback.record.policy.unwrap().fallback,
            Some(FallbackReason::MissingPolicy)
        );
        let (legacy, _) = GameState::new(
            Ruleset::for_version(2).unwrap(),
            &[RosterEntry::new(UnitKind::Knight, true)],
            &[RosterEntry::new(UnitKind::Bomber, true)],
            9,
        );
        let fallback = decide(&legacy, Ok(model), None).unwrap();
        assert_eq!(
            fallback.record.policy.unwrap().fallback,
            Some(FallbackReason::IncompatiblePolicy)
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

    #[test]
    fn session_ids_are_stable_per_owner_request_and_distinct_across_owners() {
        assert_eq!(session_id("ws-a", "R1"), session_id("ws-a", "R1"));
        assert_ne!(session_id("ws-a", "R1"), session_id("ws-b", "R1"));
        assert!(session_id("ws-a", "R1").starts_with("bbk-"));
        assert_eq!(session_id("ws-a", "R1").len(), 28);
    }
}
