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

use argos_osint_core::bbk::autopilot;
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
use fleetworks_contracts::bbk::DecisionStage;
use fleetworks_contracts::bbk::EventRecord;
use fleetworks_contracts::bbk::FallbackReason;
use fleetworks_contracts::bbk::HistoryPage;
use fleetworks_contracts::bbk::HistoryQuery;
use fleetworks_contracts::bbk::PlanView;
use fleetworks_contracts::bbk::Posture;
use fleetworks_contracts::bbk::Rejection;
use fleetworks_contracts::bbk::RejectionCode;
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
use fleetworks_contracts::qa_worker::qa_plain_reason;
use fleetworks_contracts::qa_worker::QaChoiceAnswer;
use fleetworks_contracts::qa_worker::QaChoiceRequest;
use fleetworks_contracts::qa_worker::QaReasonRequest;
use fleetworks_contracts::qa_worker::QA_MAX_REASON_TOKENS;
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
}

/// What a stage offers: the model's labels, the labels shown and recorded, and the
/// planner's view of each option.
struct StageAsk {
    kind: StageKind,
    prompt: Option<String>,
    /// Labels the worker scores (distinct first tokens), e.g. `advance` or `1`.
    model: Vec<String>,
    /// Labels shown and recorded, e.g. `ADVANCE` or `A1`.
    shown: Vec<String>,
    summaries: Vec<String>,
    planner: Vec<Option<i64>>,
    /// The planner's pick, used on fallback.
    fallback: usize,
    note: Option<String>,
}

/// Softmax probabilities in thousandths for finite scores; `None` when any is not finite.
fn probabilities(scores: &[f32]) -> Option<Vec<u16>> {
    let finite: Vec<f64> = scores.iter().map(|score| f64::from(*score)).collect();
    if finite.iter().any(|score| !score.is_finite()) {
        return None;
    }
    let top = finite.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let total: f64 = finite.iter().map(|score| (score - top).exp()).sum();
    Some(
        finite
            .iter()
            .map(|score| ((score - top).exp() / total * 1000.0).round() as u16)
            .collect(),
    )
}

/// Run one model stage: the model's validated pick, else the planner's (fallback).
async fn ask_stage(
    chooser: Option<&Arc<dyn PlanChooser>>,
    decision: &str,
    ask: StageAsk,
) -> (usize, DecisionStage) {
    let stage_name = match ask.kind {
        StageKind::Posture => "posture",
        StageKind::Route => "route",
    };
    let mut stage = DecisionStage {
        stage: ask.kind,
        prompt: None,
        options: ask
            .shown
            .iter()
            .enumerate()
            .map(|(index, label)| StageOption {
                label: label.clone(),
                summary: ask.summaries.get(index).cloned().unwrap_or_default(),
                planner_score: ask.planner.get(index).copied().flatten(),
                logit_milli: None,
                probability_permille: None,
            })
            .collect(),
        choice: ask.shown.get(ask.fallback).cloned().unwrap_or_default(),
        source: DecisionSource::Fallback,
        reason: None,
        raw_label: None,
        wrote: None,
        latency_ms: None,
        prompt_tokens: None,
        token_limit: None,
        note: ask.note,
    };
    let fallback = |mut stage: DecisionStage, reason: FallbackReason| {
        stage.reason = Some(reason);
        (ask.fallback, stage)
    };
    if ask.model.len() < 2 {
        return fallback(stage, FallbackReason::SinglePlan);
    }
    let Some(chooser) = chooser else {
        return fallback(stage, FallbackReason::Unavailable);
    };
    let Some(prompt) = ask.prompt else {
        return fallback(stage, FallbackReason::Error);
    };
    stage.prompt = Some(fleetworks_contracts::bbk::cap_packet(prompt.clone()));
    let request = QaChoiceRequest::new(
        format!("{decision}_{stage_name}"),
        prompt,
        ask.model.clone(),
    );
    let started = Instant::now();
    let outcome = tokio::time::timeout(CHOICE_TIMEOUT, chooser.choose(request)).await;
    stage.latency_ms = Some(u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX));
    let answer = match outcome {
        Ok(Ok(answer)) => answer,
        Ok(Err(reason)) => return fallback(stage, reason),
        Err(_) => return fallback(stage, FallbackReason::Timeout),
    };
    if answer.input_tokens > 0 {
        stage.prompt_tokens = Some(answer.input_tokens);
    }
    if answer.position_tokens > 0 {
        stage.token_limit = Some(answer.position_tokens);
    }
    if answer.scores.len() == stage.options.len() {
        let shares = probabilities(&answer.scores);
        for (index, option) in stage.options.iter_mut().enumerate() {
            option.logit_milli = Some((f64::from(answer.scores[index]) * 1000.0).round() as i32);
            option.probability_permille = shares.as_ref().map(|shares| shares[index]);
        }
    }
    stage.raw_label = answer.choice.clone();
    let picked = answer
        .choice
        .and_then(|label| ask.model.iter().position(|model| *model == label));
    tracing::info!(
        target: "bbk",
        stage = stage_name,
        latency_ms = ?stage.latency_ms,
        prompt_tokens = ?stage.prompt_tokens,
        model_choice = picked.is_some(),
        "Auto pilot stage"
    );
    let Some(index) = picked else {
        return fallback(stage, FallbackReason::Malformed);
    };
    stage.choice = ask.shown[index].clone();
    stage.source = DecisionSource::Autopilot;
    stage.wrote = Some(
        serde_json::json!({
            "v": AUTOPILOT_RECORD_VERSION,
            "decision": decision,
            "stage": stage_name,
            "choice": stage.choice,
        })
        .to_string(),
    );
    (index, stage)
}

/// Both stages of one Auto pilot selection and the commands they chose.
struct TwoStage {
    record: AutopilotDecision,
    commands: Vec<Command>,
}

/// Posture, then route, from the acting unit's own view. Each stage falls back to the
/// planner's pick on its own; END_TURN is an option in both.
async fn decide(chooser: Option<Arc<dyn PlanChooser>>, state: &GameState) -> Option<TwoStage> {
    let unit = state.active()?.clone();
    let belief = perspective::belief_state(state, unit.team);
    let rules = Ruleset::for_version(state.ruleset).unwrap_or(Ruleset::current());
    let planned = {
        let belief = belief.clone();
        tokio::task::spawn_blocking(move || planner::best_posture(&belief, rules))
            .await
            .ok()?
    };
    let (best, advance, retreat, idle) = planned;
    let decision = Decision::id(state.revision, state.controller_epoch);
    let (posture_index, posture_stage) = ask_stage(
        chooser.as_ref(),
        &decision,
        StageAsk {
            kind: StageKind::Posture,
            prompt: autopilot::posture_prompt(&belief, rules),
            model: autopilot::POSTURE_LABELS.map(str::to_owned).to_vec(),
            shown: Posture::ALL
                .map(|posture| posture.label().to_owned())
                .to_vec(),
            summaries: Vec::new(),
            planner: vec![advance.value, retreat.value, idle],
            fallback: Posture::ALL
                .iter()
                .position(|posture| *posture == best)
                .unwrap_or(2),
            note: None,
        },
    )
    .await;
    let posture = Posture::ALL[posture_index];
    let mut stages = vec![posture_stage];
    let mut plans = Vec::new();
    let mut choice = Posture::EndTurn.label().to_owned();
    let mut commands = vec![Command::EndTurn];
    if posture != Posture::EndTurn {
        let set = if posture == Posture::Advance {
            advance
        } else {
            retreat
        };
        plans = set
            .routes
            .iter()
            .enumerate()
            .map(|(index, route)| PlanView {
                choice: format!("{}{}", posture.route_prefix(), index + 1),
                commands: route.commands.clone(),
                score: route.score,
                summary: route.summary(),
            })
            .collect();
        let mut shown: Vec<String> = plans.iter().map(|plan| plan.choice.clone()).collect();
        shown.push(Posture::EndTurn.label().to_owned());
        let mut summaries: Vec<String> = plans.iter().map(|plan| plan.summary.clone()).collect();
        summaries.push("End turn".to_owned());
        let mut planner_scores: Vec<Option<i64>> =
            set.routes.iter().map(|route| Some(route.score)).collect();
        planner_scores.push(None);
        let (route_index, route_stage) = ask_stage(
            chooser.as_ref(),
            &decision,
            StageAsk {
                kind: StageKind::Route,
                prompt: autopilot::route_prompt(
                    &belief,
                    rules,
                    posture,
                    &set.routes,
                    set.note.as_deref(),
                ),
                model: autopilot::route_labels(&set.routes),
                shown,
                summaries,
                planner: planner_scores,
                // The posture's top route, or END_TURN when it has none.
                fallback: 0,
                note: set.note.clone(),
            },
        )
        .await;
        choice = route_stage.choice.clone();
        if let Some(route) = set.routes.get(route_index) {
            commands = route.commands.clone();
        }
        stages.push(route_stage);
    }
    let source = if stages
        .iter()
        .all(|stage| stage.source == DecisionSource::Autopilot)
    {
        DecisionSource::Autopilot
    } else {
        DecisionSource::Fallback
    };
    Some(TwoStage {
        record: AutopilotDecision {
            v: AUTOPILOT_RECORD_VERSION,
            decision,
            turn: state.turn,
            revision: state.revision,
            unit: unit.id,
            team: unit.team,
            posture: Some(posture),
            stages,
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
        },
        commands,
    })
}

/// The written reason for a selection, or why there is none.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct Explained {
    text: Option<String>,
    missing: Option<FallbackReason>,
    ms: Option<u32>,
    asked: bool,
}

impl Explained {
    fn missing(reason: FallbackReason, ms: Option<u32>, asked: bool) -> Self {
        Self {
            text: None,
            missing: Some(reason),
            ms,
            asked,
        }
    }

    fn attach(self, record: &mut AutopilotDecision) {
        record.reason_text = self.text;
        record.reason_missing = self.missing;
        record.reason_ms = self.ms;
        record.reason_max_tokens = self.asked.then_some(QA_MAX_REASON_TOKENS);
    }
}

/// Ask the shared worker why it made its last pick (the route, or END_TURN at the
/// posture). The choice and the plan never depend on the answer; it runs alongside the
/// plan and never waits for an Inbox turn.
async fn explain(
    chooser: Option<Arc<dyn PlanChooser>>,
    stage: Option<&DecisionStage>,
    decision: String,
) -> Explained {
    let Some(stage) = stage else {
        return Explained::missing(FallbackReason::Error, None, false);
    };
    if stage.source != DecisionSource::Autopilot {
        return Explained::missing(stage.reason.unwrap_or(FallbackReason::Error), None, false);
    }
    let (Some(chooser), Some(prompt), Some(raw)) =
        (chooser, stage.prompt.as_deref(), stage.raw_label.as_deref())
    else {
        return Explained::missing(FallbackReason::Unavailable, None, false);
    };
    let request = QaReasonRequest::new(
        format!("{decision}_reason"),
        format!("{prompt} {raw}\nReason for {}:", stage.choice),
    );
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
                asked: true,
            },
            None => Explained::missing(FallbackReason::Malformed, ms, true),
        },
        Ok(Ok(None)) => Explained::missing(FallbackReason::Malformed, ms, true),
        Ok(Err(reason)) => Explained::missing(reason, ms, true),
        Err(_) => Explained::missing(FallbackReason::Timeout, ms, true),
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
            // Posture, then route; each stage falls back to the planner's pick on its own.
            let Some(TwoStage {
                mut record,
                commands,
            }) = decide(self.chooser(), &current).await
            else {
                break;
            };
            run.source = record.source;
            sources.push(record.source);
            tracing::info!(
                target: "bbk",
                session = %request.session,
                unit = %unit,
                decided_ms = started.elapsed().as_millis(),
                steps = commands.len(),
                "Auto pilot route selected"
            );
            let offset = total.accepted;
            // The route runs and commits while the worker writes its reason; the reason is
            // attached to the record afterwards and never changes the move.
            // shortcut: the receipt waits for the reason (at most REASON_TIMEOUT); a detached
            // record update would return sooner if that wait shows in play.
            let last = record.stages.last().cloned();
            let (step, explained) = tokio::join!(
                run.execute(current.clone(), current.revision, &commands, offset),
                explain(self.chooser(), last.as_ref(), record.decision.clone()),
            );
            let step = step?;
            explained.attach(&mut record);
            record.ran = u16::try_from(step.accepted).unwrap_or(u16::MAX);
            record.cut_short = step.accepted < commands.len();
            // The actions are committed; a lost record only reads as "not recorded".
            if let Err(error) =
                store::record_decision(&self.inner.repo, &request.session, &record).await
            {
                tracing::warn!(target: "bbk", %error, "Auto pilot decision not recorded");
            }
            total.autopilot.push(record);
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
    use std::sync::Arc;

    use super::session_id;
    use super::ChoiceFuture;
    use super::PlanChooser;
    use super::ReasonFuture;
    use argos_osint_core::bbk::planner;
    use fleetworks_contracts::bbk::Command;
    use fleetworks_contracts::bbk::DecisionSource;
    use fleetworks_contracts::bbk::FallbackReason;
    use fleetworks_contracts::bbk::Posture;
    use fleetworks_contracts::bbk::StageKind;
    use fleetworks_contracts::qa_worker::QaChoiceAnswer;
    use fleetworks_contracts::qa_worker::QaChoiceRequest;
    use fleetworks_contracts::qa_worker::QaReasonRequest;

    /// Answers each stage with a fixed label (`None` = the worker is busy) and every
    /// option scored; its reason is fixed text, an error, or never arrives.
    struct Scripted {
        posture: Option<&'static str>,
        route: Option<&'static str>,
        reason: Result<&'static str, FallbackReason>,
        hang: bool,
        requests: std::sync::Mutex<Vec<QaChoiceRequest>>,
    }

    impl Scripted {
        fn new(posture: Option<&'static str>, route: Option<&'static str>) -> Self {
            Self {
                posture,
                route,
                reason: Err(FallbackReason::Busy),
                hang: false,
                requests: std::sync::Mutex::new(Vec::new()),
            }
        }
    }

    impl PlanChooser for Scripted {
        fn choose(&self, request: QaChoiceRequest) -> ChoiceFuture<'_> {
            let answer = if request.request_id.ends_with("_posture") {
                self.posture
            } else {
                self.route
            };
            let scores = (0..request.options.len()).map(|n| n as f32).collect();
            self.requests.lock().unwrap().push(request);
            Box::pin(async move {
                let label = answer.ok_or(FallbackReason::Busy)?;
                Ok(QaChoiceAnswer {
                    choice: Some(label.to_owned()),
                    scores,
                    input_tokens: 150,
                    position_tokens: 1024,
                })
            })
        }

        fn reason(&self, request: QaReasonRequest) -> ReasonFuture<'_> {
            let answer = self.reason.map(|text| Some(text.to_owned()));
            let hang = self.hang;
            Box::pin(async move {
                request.validate().unwrap();
                assert!(
                    request.prompt.contains("\nReason for "),
                    "{}",
                    request.prompt
                );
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

    fn chooser(scripted: Scripted) -> Option<Arc<dyn PlanChooser>> {
        Some(Arc::new(scripted))
    }

    #[tokio::test]
    async fn two_stages_pick_a_posture_then_a_route_and_record_both() {
        let state = board();
        let decided = super::decide(chooser(Scripted::new(Some("advance"), Some("2"))), &state)
            .await
            .expect("an acting unit");
        let record = &decided.record;
        assert_eq!(record.posture, Some(Posture::Advance));
        assert_eq!(record.source, DecisionSource::Autopilot);
        let posture = record.stage(StageKind::Posture).unwrap();
        let labels: Vec<&str> = posture.options.iter().map(|o| o.label.as_str()).collect();
        assert_eq!(labels, ["ADVANCE", "RETREAT", "END_TURN"]);
        assert!(posture.options.iter().all(|o| o.logit_milli.is_some()));
        assert_eq!(posture.choice, "ADVANCE");
        assert_eq!(posture.raw_label.as_deref(), Some("advance"));
        assert!(posture
            .wrote
            .as_deref()
            .unwrap()
            .contains(r#""stage":"posture""#));
        assert_eq!(
            (posture.prompt_tokens, posture.token_limit),
            (Some(150), Some(1024))
        );
        let prompt = posture.prompt.as_deref().unwrap();
        assert!(
            !prompt.contains("Routes:") && !prompt.contains("Plans:"),
            "no move list"
        );
        let route = record.stage(StageKind::Route).unwrap();
        // The opening turn has 3 AP, so this board offers 2 advance routes and says why.
        assert!(record.plans.len() >= 2, "{:?}", route.note);
        assert_eq!(
            route.note.is_some(),
            record.plans.len() < planner::MIN_ROUTES,
            "a shortage, and only a shortage, carries a note"
        );
        assert_eq!(route.options.len(), record.plans.len() + 1);
        assert_eq!(route.options.last().unwrap().label, "END_TURN");
        assert_eq!(
            (route.choice.as_str(), record.choice.as_deref()),
            ("A2", Some("A2"))
        );
        assert_eq!(decided.commands, record.plans[1].commands);
        assert!(route.prompt.as_deref().unwrap().contains("0. End turn"));
        let total: u32 = route
            .options
            .iter()
            .filter_map(|o| o.probability_permille.map(u32::from))
            .sum();
        assert!((995..=1005).contains(&total), "{total}");
        // The other side sees only that a decision happened.
        let unit = state.active().unwrap();
        let other = record.project(unit.team.other());
        assert!(other.hidden && other.stages.is_empty() && other.plans.is_empty());
        let wire = serde_json::to_string(&other).unwrap();
        assert!(
            !wire.contains("stages") && !wire.contains("prompt"),
            "{wire}"
        );
    }

    #[tokio::test]
    async fn each_stage_falls_back_on_its_own_and_end_turn_is_always_offered() {
        let state = board();
        let rules = fleetworks_contracts::bbk::Ruleset::current();
        let belief =
            argos_osint_core::bbk::perspective::belief_state(&state, state.active().unwrap().team);
        let (planned, ..) = planner::best_posture(&belief, rules);
        // Call 1 busy: the planner's posture, then the model still picks the route.
        let busy = super::decide(chooser(Scripted::new(None, Some("1"))), &state)
            .await
            .unwrap();
        let posture = busy.record.stage(StageKind::Posture).unwrap();
        assert_eq!(posture.source, DecisionSource::Fallback);
        assert_eq!(posture.reason, Some(FallbackReason::Busy));
        assert_eq!(posture.choice, planned.label());
        assert_eq!(busy.record.source, DecisionSource::Fallback);
        if let Some(route) = busy.record.stage(StageKind::Route) {
            assert_eq!(
                route.source,
                DecisionSource::Autopilot,
                "stage 2 still asks"
            );
        }
        // Call 2 answers outside its labels: the posture's top route.
        let odd = super::decide(chooser(Scripted::new(Some("advance"), Some("9"))), &state)
            .await
            .unwrap();
        let route = odd.record.stage(StageKind::Route).unwrap();
        assert_eq!(
            (route.source, route.reason, route.choice.as_str()),
            (
                DecisionSource::Fallback,
                Some(FallbackReason::Malformed),
                "A1"
            )
        );
        assert_eq!(odd.commands, odd.record.plans[0].commands);
        // No model: both stages fall back and nothing is sent.
        let alone = super::decide(None, &state).await.unwrap();
        assert!(alone.record.stages.iter().all(|stage| stage.reason
            == Some(FallbackReason::Unavailable)
            && stage.prompt.is_none()));
        // END_TURN at the posture: one stage, and the turn just ends.
        let rest = super::decide(chooser(Scripted::new(Some("end"), None)), &state)
            .await
            .unwrap();
        assert_eq!(rest.record.stages.len(), 1);
        assert_eq!(rest.record.choice.as_deref(), Some("END_TURN"));
        assert_eq!(rest.commands, [Command::EndTurn]);
        // END_TURN at the route stage is the model's own pick.
        let stop = super::decide(chooser(Scripted::new(Some("advance"), Some("0"))), &state)
            .await
            .unwrap();
        assert_eq!(stop.record.choice.as_deref(), Some("END_TURN"));
        assert_eq!(stop.commands, [Command::EndTurn]);
    }

    #[tokio::test(start_paused = true)]
    async fn the_route_reason_attaches_text_or_why_not_and_never_changes_the_choice() {
        let state = board();
        for (reason, hang, text, missing) in [
            (
                Ok(" It <i>hits</i> first. Then"),
                false,
                Some("It ihits/i first."),
                None,
            ),
            (
                Err(FallbackReason::Busy),
                false,
                None,
                Some(FallbackReason::Busy),
            ),
            (Ok("late"), true, None, Some(FallbackReason::Timeout)),
            (Ok(" <> "), false, None, Some(FallbackReason::Malformed)),
        ] {
            let scripted = Scripted {
                reason,
                hang,
                ..Scripted::new(Some("advance"), Some("2"))
            };
            let chooser = chooser(scripted);
            let mut decided = super::decide(chooser.clone(), &state).await.unwrap();
            let last = decided.record.stages.last().cloned();
            let explained =
                super::explain(chooser, last.as_ref(), decided.record.decision.clone()).await;
            explained.attach(&mut decided.record);
            assert_eq!(
                decided.record.choice.as_deref(),
                Some("A2"),
                "the reason never decides"
            );
            assert_eq!(decided.record.reason_text.as_deref(), text);
            assert_eq!(decided.record.reason_missing, missing);
            assert_eq!(decided.record.reason_max_tokens, Some(40));
        }
        // A fallback route asks for no reason and says why.
        let fallback = super::decide(chooser(Scripted::new(Some("advance"), None)), &state)
            .await
            .unwrap();
        let last = fallback.record.stages.last().cloned();
        let explained = super::explain(
            chooser(Scripted::new(None, None)),
            last.as_ref(),
            fallback.record.decision.clone(),
        )
        .await;
        assert_eq!(
            (explained.text, explained.missing, explained.asked),
            (None, Some(FallbackReason::Busy), false)
        );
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
            // The first offered option at each stage: a posture, then its top route.
            let scores = vec![1.0; request.options.len()];
            let choice = request.options.first().cloned();
            Box::pin(async move {
                Ok(QaChoiceAnswer {
                    choice,
                    scores,
                    input_tokens: 120,
                    position_tokens: 1024,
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
        assert_eq!(first.posture, Some(Posture::Advance));
        assert_eq!(first.stages.len(), 2, "posture, then route");
        let route = first.stage(StageKind::Route).expect("route stage");
        assert_eq!(
            (route.raw_label.as_deref(), route.choice.as_str()),
            (Some("1"), "A1")
        );
        assert_eq!(
            (route.prompt_tokens, route.token_limit),
            (Some(120), Some(1024))
        );
        assert_eq!(first.reason_max_tokens, Some(40));
        assert!(!first.hidden);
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
        assert!(hidden.hidden && hidden.stages.is_empty() && hidden.reason_text.is_none());
    }

    #[test]
    fn session_ids_are_stable_per_owner_request_and_distinct_across_owners() {
        assert_eq!(session_id("ws-a", "R1"), session_id("ws-a", "R1"));
        assert_ne!(session_id("ws-a", "R1"), session_id("ws-b", "R1"));
        assert!(session_id("ws-a", "R1").starts_with("bbk-"));
        assert_eq!(session_id("ws-a", "R1").len(), 28);
    }
}
