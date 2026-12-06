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
use fleetworks_contracts::bbk::AutopilotDecision;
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
use fleetworks_contracts::bbk::FallbackReason;
use fleetworks_contracts::bbk::HistoryPage;
use fleetworks_contracts::bbk::HistoryQuery;
use fleetworks_contracts::bbk::LabelScore;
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
use fleetworks_contracts::bbk::AUTOPILOT_RECORD_VERSION;
use fleetworks_contracts::bbk::BBK_APP_ID;
use fleetworks_contracts::bbk::BBK_SUBTITLE;
use fleetworks_contracts::bbk::BBK_TITLE;
use fleetworks_contracts::bbk::MAX_AUTOPILOT_PLANS;
use fleetworks_contracts::qa_worker::qa_plain_reason;
use fleetworks_contracts::qa_worker::QaChoiceAnswer;
use fleetworks_contracts::qa_worker::QaChoiceRequest;
use fleetworks_contracts::qa_worker::QaReasonRequest;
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
/// Upper bound on one written reason (the worker stops itself at 2 s).
const REASON_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

/// Future returned by [`PlanChooser::choose`].
pub type ChoiceFuture<'a> =
    Pin<Box<dyn Future<Output = Result<QaChoiceAnswer, FallbackReason>> + Send + 'a>>;
/// Future returned by [`PlanChooser::reason`].
pub type ReasonFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Option<String>, FallbackReason>> + Send + 'a>>;

/// The shared admitted model, seen only through isolated BBK commands.
///
/// The Embedded companion implements this over the Inbox model owner. `choose` returns
/// the selected option label (`None` when the model could not score the options) with
/// every option's score; `reason` writes one short sentence for a choice already made.
/// Both report why they could not answer (busy, not negotiated, timeout, error).
pub trait PlanChooser: Send + Sync + 'static {
    fn choose(&self, request: QaChoiceRequest) -> ChoiceFuture<'_>;
    fn reason(&self, request: QaReasonRequest) -> ReasonFuture<'_>;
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

    async fn select(&self, state: &GameState, plans: &[planner::Plan]) -> Selection {
        select_plan(self.chooser(), state, plans).await
    }
}

/// One plan selection: the index that runs, where it came from, and what was sent.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Selection {
    index: usize,
    source: DecisionSource,
    reason: Option<FallbackReason>,
    latency_ms: Option<u32>,
    /// The prompt exactly as sent to the model, when one was sent.
    packet: Option<String>,
    /// The worker's label exactly as returned.
    raw_label: Option<String>,
    /// First-token logits per option, in shortlist order.
    scores: Vec<f32>,
}

impl Selection {
    fn fallback(reason: FallbackReason) -> Self {
        Self {
            index: 0,
            source: DecisionSource::Fallback,
            reason: Some(reason),
            latency_ms: None,
            packet: None,
            raw_label: None,
            scores: Vec::new(),
        }
    }

    /// Each option's logit and softmax probability over the shortlist.
    fn label_scores(&self) -> Vec<LabelScore> {
        let finite: Vec<f64> = self
            .scores
            .iter()
            .map(|score| f64::from(*score))
            .filter(|score| score.is_finite())
            .collect();
        if finite.len() != self.scores.len() {
            return Vec::new();
        }
        let top = finite.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let total: f64 = finite.iter().map(|score| (score - top).exp()).sum();
        finite
            .iter()
            .enumerate()
            .map(|(index, score)| LabelScore {
                choice: format!("C{}", index + 1),
                logit_milli: (score * 1000.0).round() as i32,
                probability_permille: ((score - top).exp() / total * 1000.0).round() as u16,
            })
            .collect()
    }

    /// The versioned record for this selection, before its plan runs.
    fn record(&self, state: &GameState, plans: &[planner::Plan]) -> Option<AutopilotDecision> {
        let unit = state.active()?;
        Some(AutopilotDecision {
            v: AUTOPILOT_RECORD_VERSION,
            decision: Decision::id(state.revision, state.controller_epoch),
            turn: state.turn,
            revision: state.revision,
            unit: unit.id.clone(),
            team: unit.team,
            packet: self
                .packet
                .clone()
                .map(fleetworks_contracts::bbk::cap_packet),
            plans: plans
                .iter()
                .take(MAX_AUTOPILOT_PLANS)
                .enumerate()
                .map(|(index, plan)| plan.to_view(index))
                .collect(),
            choice: Some(format!("C{}", self.index + 1)),
            source: self.source,
            reason: self.reason,
            latency_ms: self.latency_ms,
            ran: 0,
            cut_short: false,
            hidden: false,
            scores: self.label_scores(),
            raw_label: self.raw_label.clone(),
            wrote: (self.source == DecisionSource::Autopilot).then(|| {
                let decision = Decision::id(state.revision, state.controller_epoch);
                let label = (self.index + 1).to_string();
                serde_json::to_string(&Decision::from_label(&decision, &label)).unwrap_or_default()
            }),
            reason_text: None,
            reason_missing: None,
            reason_ms: None,
        })
    }
}

/// The written reason for a selection, or why there is none.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct Explained {
    text: Option<String>,
    missing: Option<FallbackReason>,
    ms: Option<u32>,
}

impl Explained {
    fn missing(reason: FallbackReason, ms: Option<u32>) -> Self {
        Self {
            text: None,
            missing: Some(reason),
            ms,
        }
    }

    fn attach(self, record: &mut AutopilotDecision) {
        record.reason_text = self.text;
        record.reason_missing = self.missing;
        record.reason_ms = self.ms;
    }
}

/// Ask the shared worker why it picked a validated choice. The choice and the plan never
/// depend on the answer; it runs alongside the plan and never waits for an Inbox turn.
async fn explain(
    chooser: Option<Arc<dyn PlanChooser>>,
    picked: &Selection,
    decision: String,
) -> Explained {
    if picked.source != DecisionSource::Autopilot {
        return Explained::missing(picked.reason.unwrap_or(FallbackReason::Error), None);
    }
    let (Some(chooser), Some(packet)) = (chooser, picked.packet.as_deref()) else {
        return Explained::missing(FallbackReason::Unavailable, None);
    };
    let label = picked.index + 1;
    let request = QaReasonRequest::new(decision, format!("{packet} {label}\nReason for C{label}:"));
    let started = Instant::now();
    let outcome = tokio::time::timeout(REASON_TIMEOUT, chooser.reason(request)).await;
    let ms = Some(u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX));
    tracing::info!(
        target: "bbk",
        reason_ms = ?ms,
        written = matches!(outcome, Ok(Ok(Some(_)))),
        "Auto pilot reason"
    );
    match outcome {
        Ok(Ok(Some(text))) => match qa_plain_reason(&text) {
            Some(text) => Explained {
                text: Some(text),
                missing: None,
                ms,
            },
            None => Explained::missing(FallbackReason::Malformed, ms),
        },
        Ok(Ok(None)) => Explained::missing(FallbackReason::Malformed, ms),
        Ok(Err(reason)) => Explained::missing(reason, ms),
        Err(_) => Explained::missing(FallbackReason::Timeout, ms),
    }
}

/// Pick a plan index: the model's validated choice, else the top plan (fallback).
async fn select_plan(
    chooser: Option<Arc<dyn PlanChooser>>,
    state: &GameState,
    plans: &[planner::Plan],
) -> Selection {
    if plans.len() < 2 {
        return Selection::fallback(FallbackReason::SinglePlan);
    }
    let Some(chooser) = chooser else {
        return Selection::fallback(FallbackReason::Unavailable);
    };
    let Some(team) = state.active().map(|unit| unit.team) else {
        return Selection::fallback(FallbackReason::Error);
    };
    let belief = perspective::belief_state(state, team);
    let rules = Ruleset::for_version(state.ruleset).unwrap_or(Ruleset::current());
    let Some(prompt) = argos_osint_core::bbk::autopilot::prompt(&belief, rules, plans) else {
        return Selection::fallback(FallbackReason::Error);
    };
    let decision = Decision::id(state.revision, state.controller_epoch);
    let request = QaChoiceRequest::new(
        decision.clone(),
        prompt.clone(),
        argos_osint_core::bbk::autopilot::labels(plans),
    );
    let started = Instant::now();
    let outcome = tokio::time::timeout(CHOICE_TIMEOUT, chooser.choose(request)).await;
    let chosen_ms = started.elapsed().as_millis();
    let (raw_label, scores) = match &outcome {
        Ok(Ok(answer)) => (answer.choice.clone(), answer.scores.clone()),
        _ => (None, Vec::new()),
    };
    let chosen = match outcome {
        Ok(Ok(QaChoiceAnswer {
            choice: Some(label),
            ..
        })) => Decision::from_label(&decision, &label)
            .plan_index(&decision, plans.len())
            .ok_or(FallbackReason::Malformed),
        Ok(Ok(_)) => Err(FallbackReason::Malformed),
        Ok(Err(reason)) => Err(reason),
        Err(_) => Err(FallbackReason::Timeout),
    };
    tracing::info!(
        target: "bbk",
        chosen_ms,
        model_choice = chosen.is_ok(),
        "Auto pilot choice"
    );
    let (index, source, reason) = match chosen {
        Ok(index) => (index, DecisionSource::Autopilot, None),
        Err(reason) => (0, DecisionSource::Fallback, Some(reason)),
    };
    Selection {
        index,
        source,
        reason,
        latency_ms: Some(u32::try_from(chosen_ms).unwrap_or(u32::MAX)),
        packet: Some(prompt),
        raw_label,
        scores: if plans.len() == scores.len() {
            scores
        } else {
            Vec::new()
        },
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
            let picked = self.select(&current, &plans).await;
            run.source = picked.source;
            sources.push(picked.source);
            let record = picked.record(&current, &plans);
            let decision = Decision::id(current.revision, current.controller_epoch);
            let Some(plan) = plans.into_iter().nth(picked.index) else {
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
            // The plan runs and commits while the worker writes its reason; the reason is
            // attached to the record afterwards and never changes the move.
            // shortcut: the receipt waits for the reason (at most REASON_TIMEOUT); a detached
            // record update would return sooner if that wait shows in play.
            let (step, explained) = tokio::join!(
                run.execute(current.clone(), current.revision, &plan.commands, offset),
                explain(self.chooser(), &picked, decision),
            );
            let step = step?;
            if let Some(mut record) = record {
                explained.attach(&mut record);
                record.ran = u16::try_from(step.accepted).unwrap_or(u16::MAX);
                record.cut_short = step.accepted < plan.commands.len();
                // The actions are committed; a lost record only reads as "not recorded".
                if let Err(error) =
                    store::record_decision(&self.inner.repo, &request.session, &record).await
                {
                    tracing::warn!(target: "bbk", %error, "Auto pilot decision not recorded");
                }
                total.autopilot.push(record);
            }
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
    use super::ReasonFuture;
    use fleetworks_contracts::bbk::FallbackReason;
    use fleetworks_contracts::qa_worker::QaChoiceAnswer;
    use fleetworks_contracts::qa_worker::QaChoiceRequest;
    use fleetworks_contracts::qa_worker::QaReasonRequest;

    /// Records each request and answers with a fixed label; writes no reason.
    struct Fixed(&'static str, std::sync::Mutex<Vec<QaChoiceRequest>>);

    impl PlanChooser for Fixed {
        fn choose(&self, request: QaChoiceRequest) -> ChoiceFuture<'_> {
            let scores = (0..request.options.len()).map(|n| n as f32).collect();
            self.1.lock().unwrap().push(request);
            let label = self.0.to_owned();
            Box::pin(async move {
                Ok(QaChoiceAnswer {
                    choice: Some(label),
                    scores,
                })
            })
        }

        fn reason(&self, _request: QaReasonRequest) -> ReasonFuture<'_> {
            Box::pin(async { Err(FallbackReason::Busy) })
        }
    }

    struct Broken;

    impl PlanChooser for Broken {
        fn choose(&self, _request: QaChoiceRequest) -> ChoiceFuture<'_> {
            Box::pin(async { Err(FallbackReason::Busy) })
        }

        fn reason(&self, _request: QaReasonRequest) -> ReasonFuture<'_> {
            Box::pin(async { Err(FallbackReason::Busy) })
        }
    }

    /// Picks label "2"; its reason is fixed text, an error, or never arrives.
    struct Explaining(Result<&'static str, FallbackReason>, bool);

    impl PlanChooser for Explaining {
        fn choose(&self, request: QaChoiceRequest) -> ChoiceFuture<'_> {
            let scores = vec![0.5; request.options.len()];
            Box::pin(async move {
                Ok(QaChoiceAnswer {
                    choice: Some("2".to_owned()),
                    scores,
                })
            })
        }

        fn reason(&self, request: QaReasonRequest) -> ReasonFuture<'_> {
            let answer = self.0.map(|text| Some(text.to_owned()));
            let hang = self.1;
            Box::pin(async move {
                assert!(
                    request.prompt.ends_with("Reason for C2:"),
                    "{}",
                    request.prompt
                );
                request.validate().unwrap();
                if hang {
                    std::future::pending::<()>().await;
                }
                answer
            })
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
        let selection = super::select_plan(Some(chooser), &state, &plans).await;
        assert_eq!(
            (selection.index, selection.source, selection.reason),
            (
                1,
                fleetworks_contracts::bbk::DecisionSource::Autopilot,
                None
            )
        );
        let requests = fixed.1.lock().unwrap();
        let request = &requests[0];
        assert_eq!(
            selection.packet.as_deref(),
            Some(request.prompt.as_str()),
            "the recorded packet is the prompt as sent"
        );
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
        use fleetworks_contracts::bbk::DecisionSource;
        let state = board();
        let plans = super::shortlist(&state).await.unwrap();
        for (chooser, reason) in [
            (
                std::sync::Arc::new(Fixed("9", std::sync::Mutex::new(Vec::new())))
                    as std::sync::Arc<dyn PlanChooser>,
                FallbackReason::Malformed,
            ),
            (
                std::sync::Arc::new(Fixed("C2", std::sync::Mutex::new(Vec::new()))),
                FallbackReason::Malformed,
            ),
            (std::sync::Arc::new(Broken), FallbackReason::Busy),
        ] {
            let selection = super::select_plan(Some(chooser), &state, &plans).await;
            assert_eq!(
                (selection.index, selection.source, selection.reason),
                (0, DecisionSource::Fallback, Some(reason))
            );
            assert!(selection.packet.is_some(), "a sent prompt is recorded");
        }
        let none = super::select_plan(None, &state, &plans).await;
        assert_eq!(
            (none.index, none.source, none.reason, none.packet),
            (
                0,
                DecisionSource::Fallback,
                Some(FallbackReason::Unavailable),
                None
            ),
            "no model attached"
        );
        let single = super::select_plan(None, &state, &plans[..1]).await;
        assert_eq!(single.reason, Some(FallbackReason::SinglePlan));
    }

    #[tokio::test]
    async fn decision_records_carry_the_input_and_output_and_hide_from_the_other_side() {
        use fleetworks_contracts::bbk::DecisionSource;
        let state = board();
        let plans = super::shortlist(&state).await.unwrap();
        let selection = super::select_plan(Some(std::sync::Arc::new(Broken)), &state, &plans).await;
        let record = selection.record(&state, &plans).expect("an acting unit");
        let unit = state.active().unwrap();
        assert_eq!(record.unit, unit.id);
        assert_eq!(record.team, unit.team);
        assert_eq!(record.revision, state.revision);
        assert_eq!(record.choice.as_deref(), Some("C1"));
        assert_eq!(record.source, DecisionSource::Fallback);
        assert_eq!(record.reason, Some(FallbackReason::Busy));
        assert_eq!(record.plans.len(), plans.len().min(6));
        assert_eq!(record.plans[0].commands, plans[0].commands);
        assert!(record
            .packet
            .as_deref()
            .is_some_and(|packet| packet.contains(&unit.id)
                && packet.len() <= fleetworks_contracts::bbk::MAX_AUTOPILOT_PACKET_BYTES));
        // The acting side sees everything; the other side only that a decision happened.
        assert_eq!(record.project(unit.team), record);
        let other = record.project(unit.team.other());
        assert!(other.hidden);
        assert!(other.packet.is_none() && other.plans.is_empty() && other.choice.is_none());
        assert_eq!(other.reason, None);
        assert_eq!(
            (other.unit.as_str(), other.source),
            (unit.id.as_str(), record.source)
        );
        let wire = serde_json::to_string(&other).unwrap();
        assert!(
            !wire.contains("packet") && !wire.contains("plans"),
            "{wire}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn reasons_attach_text_or_why_not_and_never_change_the_choice() {
        use fleetworks_contracts::bbk::DecisionSource;
        use std::sync::Arc;
        let state = board();
        let plans = super::shortlist(&state).await.unwrap();
        let decision = format!("D{}_{}", state.revision, state.controller_epoch);
        for (chooser, text, missing) in [
            (
                Explaining(Ok(" It <i>hits</i> first. Then"), false),
                Some("It ihits/i first."),
                None,
            ),
            (
                Explaining(Err(FallbackReason::Busy), false),
                None,
                Some(FallbackReason::Busy),
            ),
            (
                Explaining(Ok("late"), true),
                None,
                Some(FallbackReason::Timeout),
            ),
            (
                Explaining(Ok(" <> "), false),
                None,
                Some(FallbackReason::Malformed),
            ),
        ] {
            let chooser: Arc<dyn PlanChooser> = Arc::new(chooser);
            let picked = super::select_plan(Some(chooser.clone()), &state, &plans).await;
            assert_eq!(
                (picked.index, picked.source),
                (1, DecisionSource::Autopilot),
                "the reason never decides the plan"
            );
            let explained = super::explain(Some(chooser), &picked, decision.clone()).await;
            assert_eq!(explained.text.as_deref(), text);
            assert_eq!(explained.missing, missing);
            let mut record = picked.record(&state, &plans).unwrap();
            explained.attach(&mut record);
            assert_eq!(record.choice.as_deref(), Some("C2"));
            assert_eq!(record.raw_label.as_deref(), Some("2"));
            assert_eq!(
                record.wrote,
                Some(format!(
                    r#"{{"v":1,"decision":"{decision}","choice":"C2"}}"#
                ))
            );
            assert_eq!(record.reason_text.as_deref(), text);
            assert_eq!(record.reason_missing, missing);
            assert_eq!(record.scores.len(), plans.len());
            let total: u32 = record
                .scores
                .iter()
                .map(|score| u32::from(score.probability_permille))
                .sum();
            assert!((995..=1005).contains(&total), "{total}");
        }
        // A fallback asks for no reason and says why.
        let fallback = super::select_plan(Some(Arc::new(Broken)), &state, &plans).await;
        let explained = super::explain(
            Some(Arc::new(Explaining(Ok("never asked"), false))),
            &fallback,
            decision,
        )
        .await;
        assert_eq!(
            (explained.text, explained.missing),
            (None, Some(FallbackReason::Busy))
        );
        let record = fallback.record(&state, &plans).unwrap();
        assert!(record.wrote.is_none() && record.raw_label.is_none() && record.scores.is_empty());
    }

    /// Writes its reason only once the move's first action has committed.
    #[cfg(feature = "embedded")]
    struct AfterMove {
        repo: argos_osint_core::storage::repo::Repository,
        session: String,
        batch: String,
    }

    #[cfg(feature = "embedded")]
    impl PlanChooser for AfterMove {
        fn choose(&self, request: QaChoiceRequest) -> ChoiceFuture<'_> {
            let scores = vec![1.0; request.options.len()];
            Box::pin(async move {
                Ok(QaChoiceAnswer {
                    choice: Some("1".to_owned()),
                    scores,
                })
            })
        }

        fn reason(&self, _request: QaReasonRequest) -> ReasonFuture<'_> {
            Box::pin(async move {
                for _ in 0..200 {
                    let steps = argos_osint_core::storage::bbk::batch_steps(
                        &self.repo,
                        &self.session,
                        &self.batch,
                    )
                    .await
                    .map_err(|_| FallbackReason::Error)?;
                    if steps > 0 {
                        return Ok(Some("Written after the move.".to_owned()));
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
                Err(FallbackReason::Error)
            })
        }
    }

    #[cfg(feature = "embedded")]
    #[tokio::test]
    async fn the_reason_is_written_after_the_move_commits_and_lands_in_the_record_and_history() {
        use fleetworks_contracts::bbk::AutopilotAvailability;
        use fleetworks_contracts::bbk::AutopilotRequest;
        use fleetworks_contracts::bbk::HistoryQuery;
        use fleetworks_contracts::bbk::RosterEntry;
        use fleetworks_contracts::bbk::SessionCreateRequest;
        use fleetworks_contracts::bbk::UnitKind;
        let root = tempfile::tempdir().unwrap();
        let repo = argos_osint_core::storage::repo::Repository::connect(
            &argos_osint_core::storage::open::Target::Embedded {
                path: root.path().join("db"),
            },
            "argos",
            "bbk_reason",
        )
        .await
        .unwrap();
        let service = super::BbkService::new(repo.clone());
        assert!(service.start().await);
        let ready = AutopilotAvailability {
            available: true,
            reason: None,
        };
        let view = service
            .create(
                "ws-a",
                SessionCreateRequest {
                    request_id: "create-1".into(),
                    name: None,
                    p1: vec![RosterEntry::new(UnitKind::Knight, true)],
                    p2: vec![RosterEntry::new(UnitKind::Bomber, true)],
                },
                ready.clone(),
            )
            .await
            .unwrap();
        let team = view.active().unwrap().team;
        service.set_chooser(Some(std::sync::Arc::new(AfterMove {
            repo: repo.clone(),
            session: view.session.clone(),
            batch: "auto-1".into(),
        })));
        let receipt = service
            .autopilot(
                "ws-a",
                AutopilotRequest {
                    session: view.session.clone(),
                    perspective: team,
                    expected_revision: view.revision,
                    request_id: "auto-1".into(),
                    controller_epoch: view.controller_epoch,
                },
                ready,
            )
            .await
            .unwrap();
        assert!(receipt.accepted > 0, "the move committed");
        let first = receipt.autopilot.first().expect("a decision record");
        assert_eq!(
            first.reason_text.as_deref(),
            Some("Written after the move.")
        );
        assert_eq!(first.raw_label.as_deref(), Some("1"));
        assert!(first.packet.is_some() && !first.hidden);
        let history = service
            .history(
                "ws-a",
                HistoryQuery {
                    session: view.session.clone(),
                    perspective: team,
                    after_turn: None,
                    limit: None,
                },
            )
            .await
            .unwrap();
        let recorded = history
            .turns
            .iter()
            .flat_map(|turn| turn.autopilot.iter())
            .next()
            .expect("the record is stored with its turn");
        assert_eq!(recorded, first);
        let other = service
            .history(
                "ws-a",
                HistoryQuery {
                    session: view.session.clone(),
                    perspective: team.other(),
                    after_turn: None,
                    limit: None,
                },
            )
            .await
            .unwrap();
        let hidden = other
            .turns
            .iter()
            .flat_map(|turn| turn.autopilot.iter())
            .next()
            .unwrap();
        assert!(hidden.hidden && hidden.packet.is_none() && hidden.reason_text.is_none());
    }

    #[test]
    fn session_ids_are_stable_per_owner_request_and_distinct_across_owners() {
        assert_eq!(session_id("ws-a", "R1"), session_id("ws-a", "R1"));
        assert_ne!(session_id("ws-a", "R1"), session_id("ws-b", "R1"));
        assert!(session_id("ws-a", "R1").starts_with("bbk-"));
        assert_eq!(session_id("ws-a", "R1").len(), 28);
    }
}
