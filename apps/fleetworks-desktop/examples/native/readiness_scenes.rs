//! Synthetic boundary observations through the unchanged production Workstation
//! page. No scene submits work, reads the user's home or performs inference.

use chrono::DateTime;
use chrono::Utc;
use fleetworks_contracts::context::Permission;
use fleetworks_contracts::readiness::MaintenanceOperation;
use fleetworks_contracts::readiness::ReadinessAction;
use fleetworks_contracts::readiness::ReadinessActionId;
use fleetworks_contracts::readiness::ReadinessCheck;
use fleetworks_contracts::readiness::ReadinessCheckId;
use fleetworks_contracts::readiness::ReadinessState;
use fleetworks_contracts::readiness::WorkstationReadiness;
use fleetworks_desktop::app::Load;
use fleetworks_desktop::connection::ConnectionStatus;
use fleetworks_desktop::Page;
use fleetworks_desktop::State;
use fleetworks_workstation::native::BackendKind;
use rune::TextEdit;

const OBSERVED: &str = "2026-01-01T00:00:00Z";

fn check(
    id: ReadinessCheckId,
    state: ReadinessState,
    reason: &str,
    explanation: &str,
) -> ReadinessCheck {
    let mut check = ReadinessCheck::new(
        id,
        state,
        reason.into(),
        explanation.into(),
        OBSERVED.into(),
    );
    check.fresh_for_ms = 30_000;
    check
}

pub fn observed(state: &mut State) {
    super::registered(state);
    let mut seed = check(
        ReadinessCheckId::ActorCatalog,
        ReadinessState::NotReady,
        "not_seeded",
        "The actor catalog has not been seeded.",
    );
    let mut seed_action = ReadinessAction::new(
        ReadinessActionId::SeedActors,
        Permission::MaintainBackend,
        false,
    );
    seed_action.disabled_reason = Some("Select a validated actor dataset before seeding".into());
    seed.actions.push(seed_action);
    let checks = vec![
        check(
            ReadinessCheckId::Gateway,
            ReadinessState::Ready,
            "authenticated",
            "The synthetic gateway authenticated this connection.",
        ),
        check(
            ReadinessCheckId::Jobs,
            ReadinessState::Ready,
            "jobs_observed",
            "The backend job dispatcher was observed.",
        ),
        seed,
        check(
            ReadinessCheckId::ActorSearch,
            ReadinessState::NotReady,
            "not_built",
            "Actor search has no serving generation yet.",
        ),
        check(
            ReadinessCheckId::ClassifierInference,
            ReadinessState::Unknown,
            "inference_not_observed",
            "No real inference receipt has been observed. Model assets or training alone do not prove inference readiness.",
        ),
    ];
    let mut readiness =
        WorkstationReadiness::new("synthetic-deployment".into(), OBSERVED.into(), checks);
    if let Load::Ready(receipt) = &state.registration.receipt {
        readiness.registration = Some(receipt.clone());
    }
    state.readiness = Load::Ready(readiness);
    state.readiness_received_at = Some(0.0);
    state.page = Page::Workstation;
}

pub fn mixed_status_checks(state: &mut State) {
    observed(state);
    if let Load::Ready(readiness) = &mut state.readiness {
        readiness
            .checks
            .retain(|probe| probe.id != ReadinessCheckId::ClassifierInference);
        for probe in &mut readiness.checks {
            *probe = match probe.id {
                ReadinessCheckId::Jobs => check(
                    probe.id,
                    ReadinessState::NotReady,
                    "process_not_ready",
                    "The Jobs service reported that its dispatcher was not ready.",
                ),
                ReadinessCheckId::ActorSearch => check(
                    probe.id,
                    ReadinessState::Running,
                    "index_catching_up",
                    "The actor index reader is catching up with committed data.",
                ),
                _ => continue,
            };
        }
        readiness.checks.push(check(
            ReadinessCheckId::Control,
            ReadinessState::Unavailable,
            "owner_unavailable",
            "The Control service is unavailable in this configuration.",
        ));
    }
}

pub fn embedded_status_checks(state: &mut State) {
    mixed_status_checks(state);
    state.backend_kind = BackendKind::Local;
    state.connection.origin = TextEdit::new("local://embedded");
    if let Load::Ready(readiness) = &mut state.readiness {
        readiness
            .checks
            .retain(|check| !check.id.requires_distributed_backend());
        readiness.checks.extend([
            check(
                ReadinessCheckId::Jobs,
                ReadinessState::NotApplicable,
                "distributed_service_only",
                "Embedded handles jobs in process.",
            ),
            check(
                ReadinessCheckId::Control,
                ReadinessState::Unknown,
                "owner_not_configured",
                "This older companion has no separate control service.",
            ),
        ]);
    }
}

pub fn workstation_healthy(state: &mut State) {
    super::registered(state);
    state.backend_kind = BackendKind::Local;
    state.connection.origin = TextEdit::new("local://embedded");
    state
        .connection
        .capabilities
        .as_mut()
        .unwrap()
        .features
        .push(fleetworks_contracts::analysis::DATASET_ANALYSIS_FEATURE.to_owned());
    let checks = [
        ReadinessCheckId::Datastore,
        ReadinessCheckId::ActorCatalog,
        ReadinessCheckId::ActorSearch,
        ReadinessCheckId::Registration,
    ]
    .into_iter()
    .map(|id| check(id, ReadinessState::Ready, "ready", "The check passed."))
    .collect();
    let mut readiness =
        WorkstationReadiness::new("synthetic-deployment".into(), OBSERVED.into(), checks);
    if let Load::Ready(receipt) = &state.registration.receipt {
        readiness.registration = Some(receipt.clone());
    }
    state.readiness = Load::Ready(readiness);
    state.readiness_received_at = Some(0.0);
    state.workstation_status_checks_open = false;
}

pub fn workstation_health_pages(state: &mut State) {
    embedded_status_checks(state);
    state.fixture_workstation_folder_bytes(3 * 1024 * 1024 * 1024);
    if let Load::Ready(readiness) = &mut state.readiness {
        for probe in &mut readiness.checks {
            match probe.id {
                ReadinessCheckId::ActorCatalog => {
                    *probe = check(
                        ReadinessCheckId::ActorCatalog,
                        ReadinessState::Ready,
                        "catalog_observed",
                        "The actor catalog contains seeded records.",
                    );
                    probe.record_count = Some(2_000);
                }
                ReadinessCheckId::ActorSearch => probe.record_count = Some(1_248),
                _ => {}
            }
        }
        readiness.checks.extend([
            check(
                ReadinessCheckId::Datastore,
                ReadinessState::Ready,
                "storage_observed",
                "The Embedded datastore responded to its readiness check.",
            ),
            check(
                ReadinessCheckId::Registration,
                ReadinessState::Ready,
                "registration_current",
                "The current workstation registration was observed.",
            ),
        ]);
    }
}

pub fn connecting(state: &mut State) {
    state.page = Page::Workstation;
    state.connection.status = ConnectionStatus::Connecting;
    state.readiness = Load::Idle;
}
pub fn unsupported(state: &mut State) {
    super::connected(state);
    let mut capabilities = state
        .connection
        .capabilities
        .take()
        .expect("synthetic capabilities");
    capabilities.api_version = 99;
    let error = capabilities
        .require_native_contract()
        .expect_err("unsupported real contract validation");
    state.connection.status = ConnectionStatus::Failed(error.to_string());
    state.readiness = Load::Idle;
    state.page = Page::Workstation;
}
pub fn status_activity(state: &mut State) {
    let reference = DateTime::parse_from_rfc3339("2026-11-12T12:00:00Z")
        .expect("synthetic activity timestamp")
        .with_timezone(&Utc);
    let at = |seconds| reference + chrono::Duration::seconds(seconds);
    let original = std::mem::replace(&mut state.connection.status, ConnectionStatus::Connecting);
    state.fixture_observe_workstation_activity(at(-58));
    state.connection.status = original;
    state.fixture_observe_workstation_activity(at(-57));
    let gateway = |state: &mut State, phase| {
        if let Load::Ready(readiness) = &mut state.readiness {
            if let Some(check) = readiness
                .checks
                .iter_mut()
                .find(|check| check.id == ReadinessCheckId::Gateway)
            {
                check.state = phase;
            }
        }
    };
    gateway(state, ReadinessState::Degraded);
    state.fixture_observe_workstation_activity(at(-50));
    gateway(state, ReadinessState::Ready);
    state.fixture_observe_workstation_activity(at(-40));
    super::jobs_scenes::workstation_updates(state);
}

pub fn stale(state: &mut State) {
    observed(state);
    status_activity(state);
    if let Load::Ready(readiness) = &mut state.readiness {
        for check in &mut readiness.checks {
            check.fresh_for_ms = 0;
        }
    }
}
pub fn checks_error(state: &mut State) {
    observed(state);
    status_activity(state);
    state.readiness = Load::Failed("Synthetic gateway could not return current checks. Retry when the connection recovers; no maintenance was started.".into());
}
pub fn permission_denied(state: &mut State) {
    observed(state);
    state
        .connection
        .capabilities
        .as_mut()
        .expect("synthetic permissions")
        .permissions
        .retain(|permission| *permission != Permission::MaintainBackend);
    if let Load::Ready(readiness) = &mut state.readiness {
        for check in &mut readiness.checks {
            for action in &mut check.actions {
                action.allowed = false;
                action.disabled_reason = Some("Backend maintenance permission required".into());
            }
        }
    }
}
pub fn partial_seed(state: &mut State) {
    observed(state);
    if let Load::Ready(readiness) = &mut state.readiness {
        for check in &mut readiness.checks {
            match check.id {
                ReadinessCheckId::ActorCatalog => {
                    *check = self::check(
                        ReadinessCheckId::ActorCatalog,
                        ReadinessState::NotReady,
                        "seed_incomplete",
                        "A seed stopped before completion. Previously committed rows remain available; no completed seed result is implied.",
                    );
                    check.job_ids = vec!["synthetic-partial-seed-job".into()];
                }
                ReadinessCheckId::ActorSearch => {
                    *check = self::check(
                        ReadinessCheckId::ActorSearch,
                        ReadinessState::Running,
                        "partial_indexing",
                        "Committed actors are still indexing. Serving visibility has not caught up to the committed seed range.",
                    )
                }
                _ => {}
            }
        }
    }
}
pub fn partial_seed_progress(state: &mut State) {
    super::jobs_ready(state);
    if let Load::Ready(detail) = &mut state.backend.detail {
        detail.job.title = "Synthetic interrupted actor seed".into();
        detail.job.operation = "actor_seed".into();
        detail.job.state = "failed".into();
        detail.job.phase = "seed_interrupted".into();
        detail.job.progress_done = Some(650);
        detail.job.progress_total = Some(1000);
        detail.job.error_summary = "Synthetic seed stopped after the last committed batch. Previously committed actors remain; the full dataset is not seeded.".into();
        detail.maintenance_result = None;
        if let Load::Ready(jobs) = &mut state.backend.jobs {
            jobs.rows = vec![detail.job.clone()];
        }
    }
}

pub fn running_seed_progress(state: &mut State) {
    seed_progress(state, "running", "actor_seed_in_progress");
}

pub fn paused_seed_progress(state: &mut State) {
    seed_progress(state, "paused", "actor_seed_paused");
}

fn seed_progress(state: &mut State, phase: &str, disabled_reason: &str) {
    super::jobs_ready(state);
    observed(state);
    state.page = Page::Seed;
    state.backend.selected_job = None;
    if let Load::Ready(readiness) = &mut state.readiness {
        let mut seed = if phase == "paused" {
            check(
                ReadinessCheckId::ActorCatalog,
                ReadinessState::NotReady,
                "database_seed_paused",
                "The actor seed is paused. Resume or cancel it in Jobs.",
            )
        } else {
            check(
                ReadinessCheckId::ActorCatalog,
                ReadinessState::Running,
                "database_seed_running",
                "The actor seed is running.",
            )
        };
        let mut seed_action = ReadinessAction::new(
            ReadinessActionId::SeedActors,
            Permission::MaintainBackend,
            false,
        );
        seed_action.disabled_reason = Some(disabled_reason.into());
        seed.actions.push(seed_action);
        let mut search_action = ReadinessAction::new(
            ReadinessActionId::RebuildActorIndex,
            Permission::MaintainBackend,
            false,
        );
        search_action.disabled_reason = Some("actor_seed_required".into());
        for probe in &mut readiness.checks {
            if probe.id == ReadinessCheckId::ActorCatalog {
                *probe = seed.clone();
            } else if probe.id == ReadinessCheckId::ActorSearch {
                probe.actions.push(search_action.clone());
            }
        }
    }
    if let Load::Ready(detail) = &mut state.backend.detail {
        detail.job.state = phase.into();
        detail.job.progress_done = Some(650);
        let id = detail.job.id.clone();
        let operation = MaintenanceOperation::SeedActors;
        state.maintenance.set_operation_job(operation, id, false);
        state.maintenance.operation_jobs[0]
            .as_mut()
            .expect("seed job association")
            .detail = Some(detail.clone());
    }
}

pub fn inference_verified(state: &mut State) {
    observed(state);
    state.workstation_status_checks_open = true;
    if let Load::Ready(readiness) = &mut state.readiness {
        if let Some(check) = readiness
            .checks
            .iter_mut()
            .find(|check| check.id == ReadinessCheckId::ClassifierInference)
        {
            *check = self::check(
                ReadinessCheckId::ClassifierInference,
                ReadinessState::Ready,
                "model_verified",
                "Rust-BERT inference owner reports a verified active model.",
            );
        }
    }
}
pub fn inference_unverified(state: &mut State) {
    observed(state);
}
pub fn inference_error(state: &mut State) {
    observed(state);
    if let Load::Ready(readiness) = &mut state.readiness {
        for check in &mut readiness.checks {
            if check.id == ReadinessCheckId::ClassifierInference {
                *check = self::check(
                    ReadinessCheckId::ClassifierInference,
                    ReadinessState::Unavailable,
                    "inference_probe_failed",
                    "The backend reported a failed real-inference check. Existing training metadata does not make inference ready.",
                );
            }
        }
    }
}
