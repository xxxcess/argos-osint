//! Development-only same-view fixtures. No real credentials, home, gateway or browser.

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod native {
    mod appearance_scenes;
    mod connection_profile_scenes;
    mod job_action_scenes;
    mod jobs_scenes;
    mod lifecycle_scenes;
    mod log_scenes;
    mod overhaul_scenes;
    mod readiness_scenes;
    mod redesign_scenes;
    mod startup_scenes;
    mod submission_scenes;

    use fleetworks_contracts::capabilities::Capabilities;
    use fleetworks_contracts::chat::ChatSourceKind;
    use fleetworks_contracts::chat::ChatSourceReference;
    use fleetworks_contracts::chat::QaAvailabilityReason;
    use fleetworks_contracts::chat::QaFinding;
    use fleetworks_contracts::chat::QaGeneratorPreference;
    use fleetworks_contracts::chat::QaGeneratorSettings;
    use fleetworks_contracts::chat::QaModelTarget;
    use fleetworks_contracts::chat::QaNextRoute;
    use fleetworks_contracts::chat::QaPhase;
    use fleetworks_contracts::chat::QaSettings;
    use fleetworks_contracts::chat::QaStartupStage;
    use fleetworks_contracts::chat::QaThinkingTrace;
    use fleetworks_contracts::chat::QaThread;
    use fleetworks_contracts::chat::QaThreadScope;
    use fleetworks_contracts::chat::QaTurn;
    use fleetworks_contracts::chat::QaTurnLimitation;
    use fleetworks_contracts::chat::QaTurnStage;
    use fleetworks_contracts::chat::QaTurnState;
    use fleetworks_contracts::chat::QA_INBOX_NOTIFICATIONS_FEATURE;
    use fleetworks_contracts::chat::QA_JOB_NOTIFICATION_LOGS_FEATURE;
    use fleetworks_contracts::chat::QA_MODEL_SETTINGS_FEATURE;
    use fleetworks_contracts::chat::QA_TRIAGE_FEATURE;
    use fleetworks_contracts::connect::RegistrationReceipt;
    use fleetworks_contracts::context::JobOrigin;
    use fleetworks_contracts::context::OriginSource;
    use fleetworks_contracts::context::Permission;
    use fleetworks_contracts::context::RegisteredContext;
    use fleetworks_contracts::job_display_name;
    use fleetworks_contracts::qa_worker::QaContextUsage;
    use fleetworks_contracts::qa_worker::QaInferenceProfile;
    use fleetworks_contracts::readiness::DatasetKind;
    use fleetworks_contracts::readiness::DatasetRef;
    use fleetworks_contracts::readiness::MaintenanceOperation;
    use fleetworks_contracts::readiness::MaintenanceReceipt;
    use fleetworks_contracts::readiness::ReadinessAction;
    use fleetworks_contracts::readiness::ReadinessActionId;
    use fleetworks_contracts::readiness::ReadinessCheck;
    use fleetworks_contracts::readiness::ReadinessCheckId;
    use fleetworks_contracts::readiness::ReadinessState;
    use fleetworks_contracts::readiness::WorkstationReadiness;
    use fleetworks_contracts::search::ActorSearchHit;
    use fleetworks_contracts::search::ActorSearchResponse;
    use fleetworks_contracts::search::IndexState;
    use fleetworks_contracts::search::IndexStatus;
    use fleetworks_contracts::DatasetUpload;
    use fleetworks_desktop::accessibility::FixtureAccessibility;
    use fleetworks_desktop::app;
    use fleetworks_desktop::app::Intent;
    use fleetworks_desktop::app::Load;
    use fleetworks_desktop::backend::AccountMetadata;
    use fleetworks_desktop::backend::ActivityJob;
    use fleetworks_desktop::backend::JobDetail;
    use fleetworks_desktop::backend::JobLogs;
    use fleetworks_desktop::backend::LogEntry;
    use fleetworks_desktop::backend::ModelDefaults;
    use fleetworks_desktop::backend::ProfileSnapshot;
    use fleetworks_desktop::backend::ReadKind;
    use fleetworks_desktop::backend::ToolCatalog;
    use fleetworks_desktop::backend::ToolCredentialMetadata;
    use fleetworks_desktop::backend::ToolDefinition;
    use fleetworks_desktop::brain::ActorDossier;
    use fleetworks_desktop::brain::Association;
    use fleetworks_desktop::brain::AssociationLabel;
    use fleetworks_desktop::brain::ProfileField;
    use fleetworks_desktop::configuration::ConfigurationSaved;
    use fleetworks_desktop::connection::ConnectionStatus;
    use fleetworks_desktop::local_backend::BinaryDiscoveryStatus;
    use fleetworks_desktop::registration::InterfaceSnapshot;
    use fleetworks_desktop::registration::NativeInterface;
    use fleetworks_desktop::transfer::TransferConfirmation;
    use fleetworks_desktop::workspaces::WorkspaceCommand;
    use fleetworks_desktop::workspaces::WorkspaceRow;
    use fleetworks_desktop::workspaces::WorkspaceSnapshot;
    use fleetworks_desktop::Page;
    use fleetworks_desktop::State;
    use fleetworks_workstation::native::BackendKind;
    use fleetworks_workstation::native::WorkspaceState;
    use rune::AppSpec;
    use rune::TextEdit;

    fn init() -> State {
        let mut state = State::fixture();
        state.local_backend.binary_status =
            BinaryDiscoveryStatus::Ready("/fixture/bundle/argos-api-host".into());
        state
    }

    fn connected(state: &mut State) {
        let capabilities: Capabilities = serde_json::from_value(serde_json::json!({
        "api_version":1,
        "features":[fleetworks_contracts::capabilities::CONNECT_REGISTRY_FEATURE,"atlas-cycles","atlas-cycle-history-v1","tool-execution"],
        "deployment_id":"synthetic-deployment",
        "configuration_epoch":"synthetic-fresh-config-v1",
        "connect":{"version":fleetworks_contracts::connect::CONNECT_CONTRACT_VERSION,"registration_required":true},
        "workspace_control":{"version":fleetworks_contracts::connect::CONNECT_CONTRACT_VERSION,"purpose":"registration_and_activity"},
        "resource_scopes":{"atlas":"backend","brain":"backend","tools":"backend","models":"backend","profile":"backend","native_jobs_logs":"workstation_triggered_activity"},
        "search":{"actors":{"version":1,"engine":"tantivy"}},
        "permissions":["read_backend","register_workstation","read_workstation_activity","maintain_backend","manage_configuration","submit_interactive","rebind_workstation"],
        "links":{"intel_web":{"url":"http://127.0.0.1:3000/","connect_url":"http://127.0.0.1:3000/connect"}}
    })).expect("the synthetic capability fixture uses the current contract");
        state.connection.capabilities = Some(capabilities);
        state.connection.status = ConnectionStatus::Connected;
        state.fixture_select_workstation_folder();
        state.fixture_effect = Some(reply);
    }

    fn workspace_rows() -> Vec<WorkspaceRow> {
        ["default", "research"]
            .into_iter()
            .enumerate()
            .map(|(index, name)| WorkspaceRow {
                name: name.into(),
                path: format!("/fixture/home/.fleetworks/{name}").into(),
                marker: format!("synthetic-workspace-{index}"),
                protected_default: index == 0,
                state: WorkspaceState::Local,
                bindings: Vec::new(),
            })
            .collect()
    }

    fn workspaces_ready(state: &mut State) {
        connected(state);
        let rows = workspace_rows();
        state.change_workspace(rows[0].clone());
        state.workspaces.snapshot = Load::Ready(WorkspaceSnapshot {
            root: "/fixture/home/.fleetworks".into(),
            installation_marker: "synthetic-installation".into(),
            rows,
            operations: Vec::new(),
            registration_attempts: Vec::new(),
            rebind_attempts: Vec::new(),
        });
        state.page = Page::Workspaces;
    }

    fn analysis_scene(state: &mut State, scene: &str) {
        readiness_scenes::embedded_status_checks(state);
        assert!(
            state.seed_analysis_fixture(scene),
            "known analysis fixture {scene}"
        );
    }

    fn weather_scene(state: &mut State, view: &str) {
        readiness_scenes::embedded_status_checks(state);
        let csv = include_str!("../../../tools/dataset-evaluation/snapshots/weather.csv");
        assert!(state.seed_weather_fixture(view, csv));
    }

    fn registered(state: &mut State) {
        workspaces_ready(state);
        let interface = NativeInterface {
            name: "fixture-vpn".into(),
            ip: "192.0.2.42".parse().expect("fixture IP"),
        };
        state.registration.interfaces = Load::Ready(InterfaceSnapshot {
            interfaces: vec![interface.clone()],
            route_suggestion: Some(interface.ip),
        });
        state.registration.selected_interface = Some(interface);
        let receipt = RegistrationReceipt::new(
            "synthetic-deployment".into(),
            "synthetic-node".into(),
            "synthetic-registration".into(),
            Some("192.0.2.42".parse().expect("fixture IP")),
            1,
        );
        state.registration.context = Some(
            RegisteredContext::new(
                receipt.clone(),
                1,
                1,
                "synthetic-fresh-config-v1".into(),
                "synthetic-access-1".into(),
            )
            .expect("fixture registered context"),
        );
        state.registration.receipt = Load::Ready(receipt);
        state.page = Page::Workstation;
    }

    fn profile_ready(state: &mut State) {
        connected(state);
        state.backend.profile = Load::Ready(ProfileSnapshot {
            configuration_revision: 7,
            configuration_format: 1,
            accounts: vec![AccountMetadata {
                id: "synthetic-account".into(),
                provider: "local".into(),
                base_url: "http://127.0.0.1:11434".into(),
                model: "synthetic-model".into(),
                has_api_key: false,
                credential_reference: "account:synthetic-account".into(),
            }],
            tool_credentials: Vec::new(),
            setup_required: false,
            portable_schema_version: 4,
        });
        state.page = Page::Profile;
    }

    fn models_ready(state: &mut State) {
        connected(state);
        state.backend.models = Load::Ready(ModelDefaults {
            configuration_revision: 7,
            catalog: serde_json::from_value(serde_json::json!([
                {"provider":"local","account":"synthetic-account","model":"synthetic-primary","efforts":[]},
                {"provider":"local","account":"synthetic-account","model":"synthetic-fallback","efforts":[]}
            ])).expect("synthetic catalog"),
            model_variants: Default::default(),
            roles: [
                "recon_agent",
                "recon_decisions",
                "recon_analyst",
                "atlas_evaluator",
                "atlas_analyst",
                "brain_summary",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
            defaults: std::collections::BTreeMap::from([(
                "brain_summary".into(),
                serde_json::json!({"provider":"local","model":"synthetic-primary","account":"synthetic-account","fallbacks":[{"provider":"local","model":"synthetic-fallback","account":"synthetic-account"}]}),
            )]),
        });
        state.page = Page::Models;
    }

    fn model_edit_preview(state: &mut State) {
        models_ready(state);
        state.edit_model_role("brain_summary");
        state.configuration.model = TextEdit::new("synthetic-new-primary");
        state.preview_model_role(false);
    }

    fn synthetic_portable() -> Vec<u8> {
        let roles: std::collections::BTreeMap<_, _> = [
            "recon_agent",
            "recon_decisions",
            "recon_analyst",
            "atlas_evaluator",
            "atlas_analyst",
            "brain_summary",
        ]
        .into_iter()
        .map(|role| (role, serde_json::json!({"primary":null,"fallbacks":[]})))
        .collect();
        serde_json::to_vec(&serde_json::json!({"schema_version":4,"accounts":{},"roles":roles,"tool_credentials":{}})).expect("synthetic portable fixture")
    }

    fn tools_ready(state: &mut State) {
        registered(state);
        state.backend.tools = Load::Ready(ToolCatalog {
            tools: vec![
                ToolDefinition {
                    id: "synthetic-tool".into(),
                    name: "Company Registration and Address Lookup".into(),
                    category: "Company".into(),
                    description: "Find a company by its registered name and view the registry identifiers, addresses, and available filing details for the matching company.".into(),
                    inputs: vec!["name".into()],
                    restrictions: "Fixture only".into(),
                    timeout_seconds: 30,
                },
                ToolDefinition {
                    id: "synthetic-news".into(),
                    name: "News Article Lookup".into(),
                    category: "News".into(),
                    description: "Find articles by title or keyword.".into(),
                    inputs: vec!["title".into()],
                    restrictions: "Fixture only".into(),
                    timeout_seconds: 30,
                },
                ToolDefinition {
                    id: "synthetic-domain".into(),
                    name: "Domain Registration Lookup".into(),
                    category: "Domain".into(),
                    description: "Read registration and expiry dates for a domain.".into(),
                    inputs: vec!["domain".into()],
                    restrictions: "Fixture only".into(),
                    timeout_seconds: 30,
                },
            ],
        });
        state.backend.selected_tool = Some("synthetic-tool".into());
        state.page = Page::Tools;
    }

    fn vault_ready(state: &mut State) {
        registered(state);
        state.backend.profile = Load::Ready(ProfileSnapshot {
            configuration_revision: 1,
            configuration_format: 4,
            accounts: Vec::new(),
            tool_credentials: [
                ("newsdata", true, false),
                ("gnews", false, false),
                ("newsapi", true, true),
            ]
            .into_iter()
            .map(
                |(provider, primary_present, fallback_present)| ToolCredentialMetadata {
                    provider: provider.into(),
                    primary_present,
                    fallback_present,
                },
            )
            .collect(),
            setup_required: false,
            portable_schema_version: 4,
        });
        state.page = Page::Vault;
    }

    fn jobs_ready(state: &mut State) {
        registered(state);
        let job = ActivityJob {
            id: "synthetic-job".into(),
            app: "Workstation".into(),
            title: "Synthetic accepted seed".into(),
            operation: "actor_seed".into(),
            state: "running".into(),
            phase: "seeding".into(),
            active_since: String::new(),
            finished_at: String::new(),
            progress_done: Some(250),
            progress_total: Some(1000),
            error_summary: String::new(),
            private_details_available: true,
            activity_actions_available: false,
            status_only: false,
            can_cancel: false,
            can_retry: false,
            can_stop: false,
            stop_pauses: false,
            can_resume: false,
            can_delete: false,
            action_reason_code: "not_observed".into(),
        };
        jobs_scenes::install(state, vec![job.clone()]);
        state.backend.selected_job = Some(job.id.clone());
        state.backend.detail = Load::Ready(JobDetail {
            job,
            resources: Default::default(),
            maintenance_result: None,
            stages: Vec::new(),
            private_details_available: true,
            activity_actions_available: false,
        });
        state.backend.logs = Load::Ready(JobLogs {
            rows: vec![LogEntry {
                ts: "2026-01-01T00:00:00Z".into(),
                severity: "info".into(),
                message: "Synthetic committed batch observed".into(),
                job_id: "synthetic-job".into(),
            }],
            available: true,
            reason: None,
        });
        state.page = Page::Jobs;
    }

    fn maintenance_preview(state: &mut State) {
        registered(state);
        let page = state.page;
        profile_ready(state);
        state.page = page;
        let context = state
            .registration
            .context
            .as_ref()
            .expect("fixture context");
        let mut check = ReadinessCheck::new(
            ReadinessCheckId::ActorCatalog,
            ReadinessState::NotReady,
            "synthetic_not_seeded".into(),
            "Synthetic backend catalog is not seeded.".into(),
            "2026-01-01T00:00:00Z".into(),
        );
        check.fresh_for_ms = 30_000;
        check.actions.push(ReadinessAction::new(
            ReadinessActionId::SeedActors,
            Permission::MaintainBackend,
            true,
        ));
        let mut readiness = WorkstationReadiness::new(
            context.deployment_id.clone(),
            "2026-01-01T00:00:00Z".into(),
            vec![check],
        );
        if let Load::Ready(receipt) = &state.registration.receipt {
            readiness.registration = Some(receipt.clone());
        }
        readiness.configured_inputs.push(serde_json::from_value(serde_json::json!({
            "operation":"seed_actors",
            "dataset": DatasetRef::new("synthetic-dataset".into(), DatasetKind::ActorCatalog, "a".repeat(64), 1024).expect("configured fixture dataset"),
            "configuration_revision": state.configuration_revision().expect("fixture configuration")
        })).expect("configured operation input"));
        state.readiness = Load::Ready(readiness);
        state.readiness_received_at = Some(0.0);
        state.maintenance.selected_dataset = Some(
            DatasetRef::new(
                "synthetic-dataset".into(),
                DatasetKind::ActorCatalog,
                "a".repeat(64),
                1024,
            )
            .expect("fixture dataset"),
        );
        state.preview_maintenance(MaintenanceOperation::SeedActors);
    }

    fn brain_ready(state: &mut State) {
        connected(state);
        state.fixture_show_actor_search();
        state.brain.query = TextEdit::new("Harbor");
        let mut index = IndexStatus::unknown("2026-01-01T00:00:00Z".into());
        index.state = IndexState::Ready;
        index.generation = Some("synthetic-generation-1".into());
        let rows = [
            ("synthetic-actor-1", "Cooperative", "Canada"),
            ("synthetic-actor-11", "Association", "Ireland"),
            ("synthetic-actor-2", "Public body", "Canada"),
        ]
        .map(|(id, kind, country)| {
            let name = if id == "synthetic-actor-2" {
                "Harbor Planning Council"
            } else {
                "Harbor Union"
            };
            let mut hit =
                ActorSearchHit::new(id.into(), name.into(), 1, "synthetic-generation-1".into());
            hit.actor_type = Some(kind.into());
            hit.countries = vec![country.into()];
            hit
        });
        state.brain.results = Load::Ready(ActorSearchResponse::new(rows.to_vec(), index));
    }

    fn brain_dossier(state: &mut State) {
        brain_ready(state);
        state.brain.selected_actor = Some("synthetic-actor-1".into());
        populate_dossier(state);
    }

    fn synthetic_link(
        id: &str,
        label: &str,
        relationship: &str,
        date: Option<&str>,
    ) -> Association {
        Association {
            node: AssociationLabel {
                id: id.into(),
                label: label.into(),
                revision: "fixture-v1".into(),
            },
            relationship: AssociationLabel {
                id: format!("link-{id}"),
                label: relationship.into(),
                revision: String::new(),
            },
            recorded_at: date.map(str::to_owned),
        }
    }

    fn populate_dossier(state: &mut State) {
        let Some(id) = state.brain.selected_actor.clone() else {
            return;
        };
        let linked = id == "synthetic-actor-1";
        let second = id == "synthetic-actor-11";
        let mut dossier = ActorDossier {
            display_name: if linked || second {
                "Harbor Union".into()
            } else {
                "Synthetic catalog actor".into()
            },
            subtype: if linked {
                "Cooperative".into()
            } else if second {
                "Association".into()
            } else {
                "Public body".into()
            },
            identity_state: "active".into(),
            catalog_source_id: Some("synthetic-catalog".into()),
            description: Some("A synthetic actor used only for native verification.".into()),
            aliases: Vec::new(),
            metadata: Vec::new(),
            claims: Vec::new(),
            briefs: Vec::new(),
            inferences: Vec::new(),
            gaps: Vec::new(),
            truncated: false,
            id,
        };
        if linked {
            dossier.aliases.push("Harbor Cooperative".into());
            dossier.metadata = [
                ("country_of_origin", "Canada"),
                ("countries_operated_in", "Canada · Ireland"),
            ]
            .map(|(key, value)| ProfileField {
                key: key.into(),
                value: Some(value.into()),
            })
            .to_vec();
            dossier.claims = vec![
                synthetic_link(
                    "claim-1",
                    "Quay lease",
                    "concerns",
                    Some("2026-10-10T10:00:00Z"),
                ),
                synthetic_link(
                    "claim-2",
                    "Storage permit",
                    "concerns",
                    Some("2026-11-05T13:00:00Z"),
                ),
            ];
            dossier.briefs = vec![
                synthetic_link("brief-1", "December brief", "mentioned_in", None),
                synthetic_link("brief-2", "Port review", "mentioned_in", None),
            ];
            dossier.inferences = vec![synthetic_link(
                "inference-1",
                "Capacity increase",
                "concerns",
                None,
            )];
        }
        state.brain.showing_detail = true;
        state.brain.dossier = Load::Ready(dossier);
    }

    fn reply(state: &mut State, intent: &Intent) {
        if log_scenes::reply(state, intent) {
            return;
        }
        if connection_profile_scenes::reply(state, intent) {
            return;
        }
        if lifecycle_scenes::reply(state, intent) {
            return;
        }
        if job_action_scenes::reply(state, intent) {
            return;
        }
        if jobs_scenes::reply(state, intent) {
            return;
        }
        if submission_scenes::reply(state, intent) {
            return;
        }
        match intent {
            Intent::Dossier { .. } => populate_dossier(state),
            Intent::BrowseActors => {
                use fleetworks_contracts::search::ActorBrowsePage;
                let rows = [
                    ("synthetic-actor-1", "Harbor Union"),
                    ("synthetic-actor-10", "Outer Harbor Council"),
                    ("synthetic-actor-2", "Harbor Planning Council"),
                    ("synthetic-actor-3", "Harbor Transit Office"),
                    ("synthetic-actor-4", "Cove Planning Board"),
                    ("synthetic-actor-5", "Cove Transit Office"),
                    ("synthetic-actor-6", "Eastshore Council"),
                    ("synthetic-actor-7", "North Quay Office"),
                    ("synthetic-actor-8", "Port Works Authority"),
                    ("synthetic-actor-9", "South Pier Council"),
                ]
                .map(|(id, label)| ActorSearchHit::new(id.into(), label.into(), 0, String::new()))
                .to_vec();
                state.fixture_actor_catalog(ActorBrowsePage::new(rows, None));
            }
            Intent::Search { .. } => {
                let revision = state.brain.query_revision();
                let mut index = IndexStatus::unknown("2026-01-01T00:00:00Z".into());
                index.state = IndexState::Ready;
                let hit = ActorSearchHit::new(
                    "synthetic-actor-1".into(),
                    "Harbor Union".into(),
                    1,
                    "synthetic-generation-1".into(),
                );
                state
                    .brain
                    .complete_search(revision, Ok(ActorSearchResponse::new(vec![hit], index)));
            }
            Intent::Workspace(WorkspaceCommand::Select(name)) => {
                if let Load::Ready(snapshot) = &state.workspaces.snapshot {
                    if let Some(row) = snapshot.rows.iter().find(|row| &row.name == name).cloned() {
                        state.change_workspace(row);
                    }
                }
            }
            Intent::BackendRead {
                kind: ReadKind::Profile,
            } => {
                let page = state.page;
                profile_ready(state);
                state.page = page;
            }
            Intent::Register => {
                let receipt = RegistrationReceipt::new(
                    "synthetic-deployment".into(),
                    "synthetic-node".into(),
                    "synthetic-registration".into(),
                    state
                        .registration
                        .selected_interface
                        .as_ref()
                        .map(|interface| interface.ip),
                    1,
                );
                state.registration.context = Some(
                    RegisteredContext::new(
                        receipt.clone(),
                        1,
                        1,
                        "synthetic-fresh-config-v1".into(),
                        "synthetic-access-1".into(),
                    )
                    .expect("synthetic context"),
                );
                state.registration.receipt = Load::Ready(receipt);
            }
            Intent::Configuration { .. } => {
                state.configuration.result = Load::Ready(ConfigurationSaved {
                    saved: true,
                    configuration_revision: 8,
                });
                state.configuration.account_api_key.replace_text("");
                state.configuration.tool_primary.replace_text("");
                state.configuration.tool_fallback.replace_text("");
                if let Load::Ready(profile) = &mut state.backend.profile {
                    profile.configuration_revision = 8;
                }
                if let Load::Ready(models) = &mut state.backend.models {
                    models.configuration_revision = 8;
                }
            }
            Intent::PrepareProfileImport => {
                state.transfer.confirmation = Some(TransferConfirmation::Import {
                    expected_revision: 7,
                    origin_revision: state.origin_revision(),
                    file_name: "synthetic-profile.json".into(),
                    bytes: synthetic_portable(),
                });
            }
            Intent::ProfileTransfer { .. } => {
                state.transfer.result = Load::Ready(
                    "Synthetic transfer effect observed; no file or backend was changed".into(),
                )
            }
            Intent::Maintenance { operation } => {
                let Some(context) = &state.registration.context else {
                    return;
                };
                let origin = JobOrigin::new(
                    context,
                    OriginSource::Native,
                    "synthetic-maintenance-request".into(),
                    "2026-01-01T00:00:00Z".into(),
                    7,
                    Vec::new(),
                );
                state.maintenance.receipt = Load::Ready(MaintenanceReceipt::new(
                    "synthetic-job".into(),
                    *operation,
                    origin,
                    state.maintenance.selected_dataset.clone(),
                    false,
                ));
            }
            Intent::UploadDataset { kind } | Intent::DownloadGithubDataset { kind } => {
                let dataset =
                    DatasetRef::new("synthetic-dataset".into(), *kind, "a".repeat(64), 1024)
                        .expect("synthetic dataset");
                state.maintenance.selected_dataset = Some(dataset.clone());
                state.maintenance.upload = Load::Ready(
                    serde_json::from_value(
                        serde_json::json!({"dataset":dataset,"expires_in_seconds":86400,"row_count":3}),
                    )
                    .expect("synthetic upload receipt"),
                );
            }
            Intent::Datasets => {
                state.maintenance.datasets =
                    Load::Ready(fleetworks_desktop::maintenance::DatasetList {
                        rows: state.maintenance.selected_dataset.iter().cloned().collect(),
                        truncated: false,
                    });
            }
            Intent::BackendRead {
                kind: ReadKind::Models,
            } => {
                let page = state.page;
                models_ready(state);
                state.page = page;
            }
            Intent::BackendRead {
                kind: ReadKind::Tools,
            } => {
                let page = state.page;
                tools_ready(state);
                state.page = page;
            }
            Intent::BackendRead {
                kind: ReadKind::Jobs | ReadKind::JobDetail | ReadKind::Logs,
            } => {
                let page = state.page;
                jobs_ready(state);
                state.page = page;
            }
            _ => {}
        }
    }

    fn setup_connected_embedded(state: &mut State) {
        readiness_scenes::embedded_status_checks(state);
        state.setup_gateway = true;
        state.setup_advanced_open = true;
    }

    fn setup_connected_distributed(state: &mut State) {
        readiness_scenes::mixed_status_checks(state);
        state.setup_gateway = true;
        state.setup_advanced_open = true;
    }

    fn inbox(state: &mut State) {
        registered(state);
        jobs_scenes::inbox_activity(state);
        state.seed_inbox_drawer_fixture();
        state.seed_inbox_retained_job_fixture();
    }

    fn inbox_qa_off(state: &mut State, kind: BackendKind) {
        registered(state);
        state.seed_inbox_qa_drawer_fixture();
        state.backend_kind = kind;
        let can_manage = kind == BackendKind::Local;
        if can_manage {
            state.connection.origin = TextEdit::new("local://embedded");
        }
        state.seed_inbox_qa_fixture(QaSettings::new(false, QaPhase::Off, 1, 1, can_manage), None);
    }

    fn inbox_qa_unavailable(state: &mut State, reason: QaAvailabilityReason) {
        registered(state);
        state.seed_inbox_qa_drawer_fixture();
        state.backend_kind = BackendKind::Local;
        state.connection.origin = TextEdit::new("local://embedded");
        let mut settings = gpt2_settings(QaPhase::Unavailable);
        settings.availability_reason = Some(reason);
        state.seed_inbox_qa_fixture(settings, None);
    }

    fn inbox_qa_ready(state: &mut State) {
        registered(state);
        state.seed_inbox_qa_overflow_fixture();
        triage_connection(state, QaPhase::Ready);
    }

    fn gpt2_settings(phase: QaPhase) -> QaSettings {
        let mut settings = QaSettings::new(true, phase, 2, 1, true);
        settings.model_target = QaModelTarget::Gpt2Small;
        settings.generator = Some(QaGeneratorSettings::new(
            QaGeneratorPreference::Gpt2Small,
            (phase == QaPhase::Ready).then_some(settings.model_target),
            phase,
            None,
        ));
        settings.supports_next_routes = true;
        settings
    }

    fn inbox_qa_turn(
        state: &mut State,
        stage: QaTurnState,
        work: Option<QaTurnStage>,
        limitation: Option<QaTurnLimitation>,
    ) {
        registered(state);
        state.seed_inbox_qa_overflow_fixture();
        state.backend_kind = BackendKind::Local;
        state.connection.origin = TextEdit::new("local://embedded");
        let mut turn = QaTurn::queued(
            "fixture-turn-1".into(),
            "fixture-request-1".into(),
            "Why isn’t actor search ready?".into(),
        );
        turn.state = stage;
        turn.stage = work;
        turn.cursor = 1;
        turn.accepted_at = Some(1_767_225_600);
        if stage == QaTurnState::Running && work.is_none_or(|stage| stage == QaTurnStage::Writing) {
            turn.provisional_reply = Some("Let me check actor search readiness.".into());
        }
        turn.limitation = limitation;
        let profile = QaInferenceProfile::default();
        if work == Some(QaTurnStage::Writing)
            || matches!(stage, QaTurnState::Answered | QaTurnState::Canceled)
        {
            let (input_tokens, input_window) = if stage == QaTurnState::Answered {
                (634, profile.thinking_input_max)
            } else {
                (398, profile.thinking_input_target)
            };
            turn.thinking_trace = Some(QaThinkingTrace::new(
                "Check actor search readiness and the current indexing job. Search is unavailable and indexing is running. The cause remains open.".into(),
                1_400,
                input_tokens,
                29,
            ).with_input_window_tokens(input_window));
        }
        let readiness = ChatSourceReference::new(ChatSourceKind::Readiness, "actor_search".into())
            .expect("fixture search readiness source");
        let job = ChatSourceReference::new(ChatSourceKind::Job, "fixture-index-job".into())
            .expect("fixture index job");
        if matches!(stage, QaTurnState::Answered | QaTurnState::Canceled) {
            turn.completed_at = Some(1_767_225_602);
            turn.response_time_ms = Some(2_410);
            let answer = "Actor search isn’t ready.";
            turn.findings.push(QaFinding::new(
                readiness.clone(),
                "Actor search".into(),
                answer.into(),
                0,
                answer.chars().count() as u32,
                "2026-01-01T00:00:00Z".into(),
            ));
            turn.cursor = 3;
        }
        if stage == QaTurnState::Answered {
            state.selected_readiness = Some("actor_search".into());
            let indexing = "Indexing is running.";
            turn.findings.push(QaFinding::new(
                job.clone(),
                "Actor indexing job".into(),
                indexing.into(),
                0,
                indexing.len() as u32,
                "2026-01-01T00:00:01Z".into(),
            ));
            turn.cursor += 1;
            turn.reply = Some(
                "Actor search isn’t ready. Indexing is running. The cause hasn’t been confirmed."
                    .into(),
            );
            turn.context = Some(QaContextUsage::new(profile.writing_input_target, 448, 1));
            turn.next_routes = Some([
                QaNextRoute::new(
                    "actor-search-fresh".into(),
                    "Is actor search ready now?".into(),
                    Some(readiness),
                )
                .expect("fixture freshness route"),
                QaNextRoute::new(
                    "actor-index-compare".into(),
                    "What changed in the actor indexing job since the last readiness observation?"
                        .into(),
                    Some(job),
                )
                .expect("fixture comparison route"),
            ]);
            let mut prior = QaTurn::queued(
                "fixture-turn-previous".into(),
                "fixture-request-previous".into(),
                "Is actor search ready?".into(),
            );
            prior.state = QaTurnState::Answered;
            prior.accepted_at = Some(1_767_225_480);
            prior.completed_at = Some(1_767_225_515);
            prior.response_time_ms = Some(35_000);
            prior.reply = Some("Actor search was ready.".into());
            prior.cursor = 2;
            state.seed_inbox_qa_history_fixture(vec![turn.clone(), prior]);
        }
        state.seed_inbox_qa_fixture(gpt2_settings(QaPhase::Ready), Some(turn));
    }

    fn inbox_qa_writing(state: &mut State) {
        inbox_qa_turn(
            state,
            QaTurnState::Running,
            Some(QaTurnStage::Writing),
            None,
        );
    }

    fn inbox_qa_stopped(state: &mut State) {
        inbox_qa_writing(state);
        let mut turn = QaTurn::queued(
            "fixture-turn-1".into(),
            "fixture-request-1".into(),
            "Why isn’t actor search ready?".into(),
        );
        turn.state = QaTurnState::Canceled;
        turn.accepted_at = Some(1_767_225_600);
        turn.completed_at = Some(1_767_225_602);
        turn.response_time_ms = Some(2_410);
        turn.cursor = 3;
        state.seed_inbox_qa_fixture(gpt2_settings(QaPhase::Ready), Some(turn));
    }

    fn inbox_qa_answered(state: &mut State) {
        inbox_qa_turn(state, QaTurnState::Answered, None, None);
    }

    fn inbox_qa_evidence_expired(state: &mut State) {
        inbox_qa_ready(state);
        state.seed_inbox_qa_fixture(gpt2_settings(QaPhase::Ready), None);
        let source = ChatSourceReference::new(ChatSourceKind::Readiness, "actor_search".into())
            .expect("fixture search readiness source");
        let scope = QaThreadScope::Source { source };
        let mut turn = QaTurn::queued(
            "fixture-readiness-expiry-turn".into(),
            "fixture-readiness-expiry-request".into(),
            "Why isn’t actor search ready?".into(),
        );
        turn.thread = Some(scope.clone());
        turn.state = QaTurnState::InsufficientContext;
        turn.limitation = Some(QaTurnLimitation::ObservationExpired);
        turn.cursor = 3;
        turn.accepted_at = Some(1_767_225_600);
        turn.completed_at = Some(1_767_225_605);
        turn.response_time_ms = Some(5_000);
        let thread = QaThread::new(scope.clone(), "Actor Search".into(), 1_767_225_605_000);
        state.seed_inbox_threads_fixture(vec![thread], vec![turn], scope);
    }

    fn inbox_qa_answer_trace(state: &mut State) {
        inbox_qa_answered(state);
        state.fixture_show_inbox_qa_trace();
    }

    fn inbox_qa_measurement(state: &mut State) {
        use fleetworks_contracts::chat::{QaMeasurement, QaMeasurementUnit};

        registered(state);
        state.seed_inbox_qa_drawer_fixture();
        state.backend_kind = BackendKind::Local;
        state.connection.origin = TextEdit::new("local://embedded");
        let mut turn = QaTurn::queued(
            "fixture-load".into(),
            "fixture-load-request".into(),
            "How much memory was in use?".into(),
        );
        turn.state = QaTurnState::Answered;
        turn.cursor = 3;
        let answer = "The workstation was using 60% of its memory.";
        turn.reply = Some(answer.into());
        let mut finding = QaFinding::new(
            ChatSourceReference::new(ChatSourceKind::HostMetric, "memory".into())
                .expect("fixture host source"),
            "Memory".into(),
            answer.into(),
            0,
            answer.chars().count() as u32,
            "2026-01-01T00:00:00Z".into(),
        );
        finding.measurement = Some(QaMeasurement::new(
            600,
            QaMeasurementUnit::PercentTenths,
            "Memory in use".into(),
        ));
        turn.findings.push(finding);
        state.seed_inbox_qa_fixture(gpt2_settings(QaPhase::Ready), Some(turn));
        state.fixture_enable_guided_inbox();
    }

    fn inbox_qa_math_trace(state: &mut State) {
        registered(state);
        state.seed_inbox_qa_drawer_fixture();
        state.backend_kind = BackendKind::Local;
        state.connection.origin = TextEdit::new("local://embedded");
        let mut turn = QaTurn::queued(
            "fixture-math-turn".into(),
            "fixture-math-request".into(),
            "what is 5 * 5?".into(),
        );
        let profile = QaInferenceProfile::default();
        turn.state = QaTurnState::Answered;
        turn.cursor = 5;
        turn.reply = Some("The answer is 25.".into());
        turn.response_time_ms = Some(582);
        turn.thinking_trace = Some(
            QaThinkingTrace::new("5 * 5 = 25.".into(), 425, 84, 6)
                .with_input_window_tokens(profile.thinking_input_target),
        );
        turn.context = Some(QaContextUsage::new(profile.writing_input_target, 106, 1));
        state.seed_inbox_qa_fixture(gpt2_settings(QaPhase::Ready), Some(turn));
        state.fixture_show_inbox_qa_trace();
    }

    fn triage_connection(state: &mut State, phase: QaPhase) {
        state.backend_kind = BackendKind::Local;
        state.connection.origin = TextEdit::new("local://embedded");
        if let Some(capabilities) = &mut state.connection.capabilities {
            capabilities.features.push(QA_TRIAGE_FEATURE.into());
        }
        state.seed_inbox_qa_fixture(QaSettings::new(true, phase, 2, 1, true), None);
    }

    fn jobs_assistant_explain(state: &mut State) {
        jobs_ready(state);
        triage_connection(state, QaPhase::Ready);
        state
            .connection
            .capabilities
            .as_mut()
            .expect("synthetic permissions")
            .permissions
            .extend([Permission::RetryJob, Permission::DeleteJob]);
        let Load::Ready(detail) = &mut state.backend.detail else {
            panic!("Actor seed fixture must set job detail");
        };
        detail.job.title = "Actor seed".into();
        detail.job.state = "failed".into();
        detail.job.phase = "Failed".into();
        detail.job.error_summary = "Task lease expired after maximum worker recoveries".into();
        detail.job.can_retry = true;
        detail.job.can_delete = true;
        detail.job.activity_actions_available = true;
        detail.job.action_reason_code = "supported".into();
        detail.activity_actions_available = true;
        let row = detail.job.clone();
        jobs_scenes::install(state, vec![row]);
        // Keep background reads from replacing the synthetic triage connection during replay.
        state.fixture_effect = None;
    }

    fn inbox_notice_actions(state: &mut State, phase: QaPhase) {
        readiness_scenes::observed(state);
        triage_connection(state, phase);
        if let Some(capabilities) = &mut state.connection.capabilities {
            capabilities.features.push(QA_MODEL_SETTINGS_FEATURE.into());
        }
        let mut settings = QaSettings::new(true, phase, 2, 1, true);
        settings.generator = Some(QaGeneratorSettings::new(
            QaGeneratorPreference::Automatic,
            Some(settings.model_target),
            phase,
            None,
        ));
        state.seed_inbox_qa_fixture(settings, None);
        state.fixture_show_triage_notice();
    }

    fn inbox_qa_explain_notification(state: &mut State) {
        registered(state);
        triage_connection(state, QaPhase::Ready);
        let mut previous = QaTurn::queued(
            "fixture-previous-turn".into(),
            "fixture-previous-request".into(),
            "Was the actor index rebuilding?".into(),
        );
        previous.state = QaTurnState::Answered;
        previous.reply = Some("The actor index was rebuilding during the last check.".into());
        previous.response_time_ms = Some(3_420);
        state.seed_inbox_qa_fixture(gpt2_settings(QaPhase::Ready), Some(previous));
        state.fixture_show_triage_job_notice();
        // Keep background reads from replacing the synthetic triage connection during replay.
        state.fixture_effect = None;
    }

    fn inbox_qa_busy_retry(state: &mut State) {
        inbox_qa_explain_notification(state);
        state.fixture_show_inbox_qa_busy(1, "What is the current status of this job?");
    }

    fn inbox_qa_job_recovery(
        state: &mut State,
        limitation: Option<QaTurnLimitation>,
        worker_failed: bool,
    ) {
        registered(state);
        let phase = if worker_failed {
            QaPhase::Unavailable
        } else {
            QaPhase::Ready
        };
        triage_connection(state, phase);
        state
            .connection
            .capabilities
            .as_mut()
            .expect("synthetic capabilities")
            .features
            .push(QA_JOB_NOTIFICATION_LOGS_FEATURE.into());
        let mut settings = gpt2_settings(phase);
        settings.availability_reason =
            worker_failed.then_some(QaAvailabilityReason::WorkerStartFailed);
        state.seed_inbox_qa_fixture(settings, None);
        state.fixture_show_triage_actor_seed_notice();
        let mut turn = QaTurn::queued(
            "fixture-job-expiry-turn".into(),
            "fixture-job-expiry-request".into(),
            "status?".into(),
        );
        turn.state = QaTurnState::InsufficientContext;
        turn.limitation = limitation;
        turn.cursor = 3;
        turn.accepted_at = Some(1_767_225_600);
        turn.completed_at = Some(1_767_225_605);
        turn.response_time_ms = Some(5_000);
        state.fixture_show_inbox_qa_expired(1, turn);
    }

    #[derive(Clone, Copy)]
    enum InboxQaThreadScene {
        Preview,
        Conversation,
        Shortcut,
        List,
    }

    fn inbox_qa_thread_scene(state: &mut State, scene: InboxQaThreadScene) {
        registered(state);
        triage_connection(state, QaPhase::Ready);
        let mut settings = gpt2_settings(QaPhase::Ready);
        settings.supports_thread_deletion = true;
        state.seed_inbox_qa_fixture(settings, None);
        state.fixture_show_triage_actor_seed_notice();
        let job =
            ChatSourceReference::new(ChatSourceKind::Job, "fixture-actor-seed-progress".into())
                .expect("fixture job reference");
        let job_scope = QaThreadScope::Source {
            source: job.clone(),
        };
        let readiness_scope = QaThreadScope::Source {
            source: ChatSourceReference::new(ChatSourceKind::Readiness, "actor_search".into())
                .expect("fixture readiness reference"),
        };
        let title = job_display_name("actor_seed", "Actor catalog seed job");
        let entries = vec![
            QaThread::new(job_scope.clone(), title.clone(), 1_767_225_630_000),
            QaThread::new(readiness_scope, "Actor Search".into(), 1_767_225_600_000),
        ];
        let mut turns = Vec::new();
        if !matches!(scene, InboxQaThreadScene::Preview) {
            let shortcut = matches!(scene, InboxQaThreadScene::Shortcut);
            let (request, reply) = if shortcut {
                (
                    "goto-thread-fixture-actor-seed-thread-request",
                    "The seed job has processed 250 actor rows.",
                )
            } else {
                (
                    "fixture-actor-seed-thread-request",
                    "The actor catalog seed job is running. It has processed 250 of 1,000 actor rows.",
                )
            };
            let mut turn = QaTurn::queued(
                "fixture-actor-seed-thread-turn".into(),
                request.into(),
                "How far along is this job?".into(),
            );
            turn.thread = Some(job_scope.clone());
            turn.state = QaTurnState::Answered;
            turn.cursor = 4;
            turn.accepted_at = Some(1_767_225_628);
            turn.completed_at = Some(1_767_225_630);
            turn.response_time_ms = Some(1_625);
            turn.context = Some(QaContextUsage::new(480, 168, 1));
            turn.findings.push(QaFinding::new(
                job,
                title,
                reply.into(),
                0,
                reply.len() as u32,
                "2026-01-01T00:00:28Z".into(),
            ));
            turn.reply = Some(reply.into());
            turns.push(turn);
            if shortcut {
                let mut previous = QaTurn::queued(
                    "fixture-actor-seed-earlier-turn".into(),
                    "fixture-actor-seed-earlier-request".into(),
                    "Has the seed job started?".into(),
                );
                previous.thread = Some(job_scope.clone());
                previous.state = QaTurnState::Answered;
                previous.cursor = 3;
                previous.completed_at = Some(1_767_225_610);
                previous.reply = Some("The seed job has processed 125 actor rows.".into());
                turns.push(previous);
            }
        }
        let list = matches!(scene, InboxQaThreadScene::List);
        let selected = if list {
            QaThreadScope::General
        } else {
            job_scope
        };
        state.seed_inbox_threads_fixture(entries, turns, selected);
        if list {
            state.fixture_show_inbox_threads();
        }
    }

    fn analysis_studio_assistant(state: &mut State) {
        registered(state);
        triage_connection(state, QaPhase::Ready);
        assert!(state.seed_analysis_fixture("studio-delivery"));
        state.seed_inbox_qa_fixture(gpt2_settings(QaPhase::Ready), None);
        state.seed_inbox_qa_drawer_fixture();
        let job = ChatSourceReference::new(ChatSourceKind::Job, "fixture-exploration".into())
            .expect("fixture publication job");
        let scope = QaThreadScope::SourceInstance {
            source: job.clone(),
            instance_id: "fixture-studio-conversation".into(),
        };
        let title = "Delivery change investigation";
        let question = "How did delivery times change?";
        let answer = "Mean North delivery time rose from 54 to 72 minutes. The current evidence does not show why.";
        let mut turn = QaTurn::queued(
            "fixture-studio-qa-turn".into(),
            "fixture-studio-qa-request".into(),
            question.into(),
        );
        turn.thread = Some(scope.clone());
        turn.state = QaTurnState::Answered;
        turn.cursor = 4;
        turn.accepted_at = Some(1_767_225_628);
        turn.completed_at = Some(1_767_225_630);
        turn.reply = Some(answer.into());
        turn.findings.push(QaFinding::new(
            job,
            title.into(),
            answer.into(),
            0,
            answer.len() as u32,
            "2026-01-01T00:00:28Z".into(),
        ));
        state.seed_inbox_threads_fixture(
            vec![QaThread::new(
                scope.clone(),
                title.into(),
                1_767_225_630_000,
            )],
            vec![turn],
            scope,
        );
        state.fixture_enable_guided_inbox();
    }

    fn inbox_qa_general_thread_scene(state: &mut State) {
        registered(state);
        triage_connection(state, QaPhase::Ready);
        state.seed_inbox_qa_fixture(gpt2_settings(QaPhase::Ready), None);
        state.seed_inbox_qa_drawer_fixture();
        // The compatibility scene exercises collapse on companions with
        // the original transcript strip. Guided General has its own capture.
        state.seed_inbox_threads_fixture(Vec::new(), Vec::new(), QaThreadScope::General);
    }

    fn inbox_qa_general_starters(state: &mut State) {
        inbox_qa_general_thread_scene(state);
        state.fixture_enable_guided_inbox();
        if let Some(capabilities) = &mut state.connection.capabilities {
            capabilities
                .features
                .push(QA_INBOX_NOTIFICATIONS_FEATURE.into());
        }
        state.host_metrics = Load::Ready(fleetworks_desktop::workstation_dashboard::HostMetrics {
            memory_percent: Some(92.0),
            ..Default::default()
        });
    }

    fn inbox_qa_long_citations(state: &mut State) {
        registered(state);
        triage_connection(state, QaPhase::Ready);
        state.seed_inbox_qa_fixture(gpt2_settings(QaPhase::Ready), None);
        state.seed_inbox_qa_drawer_fixture();
        let source = ChatSourceReference::new(ChatSourceKind::Job, "job".repeat(42))
            .expect("fixture long job identifier");
        let scope = QaThreadScope::SourceInstance {
            source: source.clone(),
            instance_id: "fixture-long-citations".into(),
        };
        let evidence = "Unavailable".repeat(24);
        let mut turn = QaTurn::queued(
            "fixture-long-citation-turn".into(),
            "fixture-long-citation-request".into(),
            "What did this job find?".into(),
        );
        turn.thread = Some(scope.clone());
        turn.state = QaTurnState::Answered;
        turn.cursor = 4;
        turn.reply = Some(evidence.clone());
        turn.findings.push(QaFinding::new(
            source,
            "EvidenceIDWW".repeat(10),
            evidence.clone(),
            0,
            evidence.len() as u32,
            "2026-01-01T00:00:28Z".into(),
        ));
        state.seed_inbox_threads_fixture(
            vec![QaThread::new(
                scope.clone(),
                "WorkstationWWW".repeat(8),
                1_767_225_630_000,
            )],
            vec![turn],
            scope,
        );
        state.fixture_enable_guided_inbox();
    }

    fn inbox_qa_job_follow_up(state: &mut State) {
        registered(state);
        state.seed_inbox_qa_drawer_fixture();
        state.backend_kind = BackendKind::Local;
        state.connection.origin = TextEdit::new("local://embedded");
        let job =
            ChatSourceReference::new(ChatSourceKind::Job, "fixture-actor-seed-progress".into())
                .expect("fixture actor seed reference");
        let profile = QaInferenceProfile::default();
        let observation = |id: &str, question: &str, rows, at, observed_at: &str| {
            let mut turn = QaTurn::queued(
                format!("fixture-{id}-turn"),
                format!("fixture-{id}"),
                question.into(),
            );
            let percent = rows / 10;
            let text = format!(
                "Actor catalog seed job is running. Recorded progress is {rows} of 1000 actor rows processed ({percent}%)."
            );
            turn.state = QaTurnState::Answered;
            turn.cursor = 6;
            turn.accepted_at = Some(at);
            turn.completed_at = Some(at + 2);
            turn.response_time_ms = Some(1_735);
            turn.context = Some(QaContextUsage::new(profile.writing_input_target, 236, 1));
            turn.findings.push(QaFinding::new(
                job.clone(),
                "Actor catalog seed job".into(),
                text.clone(),
                0,
                text.len() as u32,
                observed_at.into(),
            ));
            turn.reply = Some(text);
            turn
        };
        let previous = observation(
            "job-progress-before",
            "How many actor rows has this job processed?",
            125,
            1_767_225_610,
            "2026-01-01T00:00:10Z",
        );
        let mut current = observation(
            "job-progress-current",
            "And now?",
            250,
            1_767_225_640,
            "2026-01-01T00:00:40Z",
        );
        current.used_previous_exchange = true;
        state.seed_inbox_qa_fixture(gpt2_settings(QaPhase::Ready), Some(current.clone()));
        state.seed_inbox_qa_history_fixture(vec![current, previous]);
    }

    fn workstation_status(state: &mut State) {
        readiness_scenes::workstation_health_pages(state);
        state.host_metrics = Load::Ready(fleetworks_desktop::workstation_dashboard::HostMetrics {
            cpu_percent: Some(18.0),
            memory_percent: Some(0.0),
            disk_percent: None,
            ..Default::default()
        });
        state.seed_inbox_qa_fixture(QaSettings::new(true, QaPhase::Ready, 2, 1, true), None);
        readiness_scenes::status_activity(state);
        state.workstation_status_checks_open = true;
    }

    fn workstation_settings(state: &mut State) {
        registered(state);
        state.fixture_show_workstation_settings();
    }

    fn assistant_settings(state: &mut State, phase: QaPhase) {
        registered(state);
        state.backend_kind = BackendKind::Local;
        state.connection.origin = TextEdit::new("local://embedded");
        let mut settings = gpt2_settings(phase);
        settings.enabled = phase != QaPhase::Off;
        settings.startup_stage =
            (phase == QaPhase::Starting).then_some(QaStartupStage::VerifyingPack);
        settings.availability_reason =
            (phase == QaPhase::Unavailable).then_some(QaAvailabilityReason::PackInvalid);
        state.seed_inbox_qa_fixture(settings, None);
        state.fixture_show_gateway_qa_details();
    }

    fn review_shared_inbox(state: &mut State) {
        readiness_scenes::embedded_status_checks(state);
        jobs_scenes::inbox_activity(state);
        state.seed_inbox_drawer_fixture();
        state.seed_inbox_retained_job_fixture();
        state.fixture_venture("installed");
        state.fixture_venture("inbox");
    }

    fn review_general_assistant(state: &mut State) {
        setup_connected_embedded(state);
        state.setup_advanced_open = false;
        inbox_qa_general_starters(state);
    }

    fn review_attached_assistant(state: &mut State) {
        setup_connected_embedded(state);
        state.setup_advanced_open = false;
        inbox_qa_thread_scene(state, InboxQaThreadScene::Conversation);
        state.fixture_enable_guided_inbox();
    }

    fn review_assistant_failure(state: &mut State) {
        setup_connected_embedded(state);
        state.setup_advanced_open = false;
        inbox_qa_unavailable(state, QaAvailabilityReason::WorkerStartFailed);
        state.seed_inbox_threads_fixture(Vec::new(), Vec::new(), QaThreadScope::General);
        state.fixture_enable_guided_inbox();
    }

    fn toolbar_telemetry_populated(state: &mut State) {
        workstation_status(state);
        state.fixture_show_connection_actions();
        state.host_metrics = Load::Ready(fleetworks_desktop::workstation_dashboard::HostMetrics {
            cpu_percent: Some(100.0),
            memory_percent: Some(89.0),
            disk_percent: Some(73.0),
            ..Default::default()
        });
    }

    enum ReviewAppearance {
        Matte,
        ReducedMotion,
    }

    fn review_appearance(state: &mut State, setup: fn(&mut State), appearance: ReviewAppearance) {
        setup(state);
        state.accessibility.fixture_override = Some(FixtureAccessibility {
            reduced_motion: matches!(appearance, ReviewAppearance::ReducedMotion),
            reduced_transparency: matches!(appearance, ReviewAppearance::Matte),
            ..FixtureAccessibility::default()
        });
    }

    fn tool_provider_keys_matte(state: &mut State) {
        review_appearance(
            state,
            redesign_scenes::tool_provider_keys,
            ReviewAppearance::Matte,
        );
    }

    fn tool_provider_keys_reduced_motion(state: &mut State) {
        review_appearance(
            state,
            redesign_scenes::tool_provider_keys,
            ReviewAppearance::ReducedMotion,
        );
    }

    pub fn run() {
        rune::run(AppSpec {
            init,
            scenes: &[
                ("venture-review-home", |state| {
                    readiness_scenes::workstation_healthy(state);
                    state.fixture_venture("inbox");
                }),
                ("venture-review-bbk", |state| {
                    state.backend_kind = BackendKind::Local;
                    state.fixture_venture("bbk-installed");
                }),
                ("venture-review-vigil", |state| {
                    readiness_scenes::workstation_healthy(state);
                    state
                        .connection
                        .capabilities
                        .as_mut()
                        .expect("registered fixture capabilities")
                        .features
                        .push(fleetworks_contracts::watch::WATCH_FEATURE.to_owned());
                    state.fixture_venture("bundled-installed");
                }),
                ("venture-review-downloads", |state| {
                    readiness_scenes::workstation_healthy(state);
                    state.fixture_venture("downloads-inbox");
                }),
                ("venture-cloud", |state| {
                    readiness_scenes::workstation_healthy(state);
                    state.fixture_venture("cloud")
                }),
                ("venture-cloud-pulse", |state| {
                    readiness_scenes::workstation_healthy(state);
                    state.fixture_venture("cloud-pulse")
                }),
                ("venture-cloud-detail", |state| {
                    readiness_scenes::workstation_healthy(state);
                    state.fixture_venture("cloud-detail")
                }),
                ("venture-cloud-critical", |state| {
                    readiness_scenes::workstation_healthy(state);
                    state.fixture_venture("cloud-critical")
                }),
                ("venture-cloud-controls", |state| {
                    readiness_scenes::workstation_healthy(state);
                    state.fixture_venture("cloud-idle");
                    state.fixture_show_connection_actions();
                }),
                ("venture-cloud-review", |state| {
                    readiness_scenes::workstation_healthy(state);
                    state.fixture_venture("cloud-review")
                }),
                ("venture-cloud-spiral", |state| {
                    state.fixture_venture("cloud-spiral")
                }),
                ("venture-cloud-idle", |state| {
                    state.fixture_venture("cloud-idle")
                }),
                ("venture-applications", |state| {
                    state.fixture_venture("applications")
                }),
                ("venture-bundled", |state| state.fixture_venture("bundled")),
                ("venture-bundled-installed", |state| {
                    state.fixture_venture("bundled-installed")
                }),
                ("venture-vigil", |state| state.fixture_venture("vigil")),
                ("venture-bbk", |state| state.fixture_venture("bbk")),
                ("venture-bbk-installed", |state| {
                    state.fixture_venture("bbk-installed")
                }),
                ("venture-apps-library", |state| {
                    state.fixture_venture("apps-library")
                }),
                ("venture-inbox", |state| state.fixture_venture("inbox")),
                ("venture-downloads", |state| {
                    state.fixture_venture("downloads-preview")
                }),
                ("venture-downloads-inbox", |state| {
                    state.fixture_venture("downloads-inbox")
                }),
                ("venture-loading", |state| state.fixture_venture("loading")),
                ("venture-unavailable", |state| {
                    state.fixture_venture("unavailable")
                }),
                ("venture-installed", |state| {
                    state.fixture_venture("installed")
                }),
                ("venture-running", |state| state.fixture_venture("running")),
                ("venture-cancelled", |state| {
                    state.fixture_venture("cancelled")
                }),
                ("venture-stale", |state| state.fixture_venture("stale")),
                ("venture-update", |state| state.fixture_venture("update")),
                ("analysis-data-collections", |state| {
                    analysis_scene(state, "data-collections")
                }),
                ("analysis-data-filtered", |state| {
                    analysis_scene(state, "data-filtered")
                }),
                ("analysis-data-opaque", |state| {
                    review_appearance(
                        state,
                        |state| analysis_scene(state, "data-collections"),
                        ReviewAppearance::Matte,
                    )
                }),
                ("analysis-data-reduced-motion", |state| {
                    review_appearance(
                        state,
                        |state| analysis_scene(state, "data-collections"),
                        ReviewAppearance::ReducedMotion,
                    )
                }),
                ("analysis-import", |state| analysis_scene(state, "import")),
                ("analysis-profiling", |state| {
                    analysis_scene(state, "profiling")
                }),
                ("analysis-profile", |state| analysis_scene(state, "profile")),
                ("analysis-actors-profile", |state| {
                    analysis_scene(state, "actors-profile")
                }),
                ("analysis-exploration-history", |state| {
                    analysis_scene(state, "exploration-history")
                }),
                ("analysis-exploration-ready", |state| {
                    analysis_scene(state, "exploration-ready")
                }),
                ("analysis-exploration-entry", |state| {
                    analysis_scene(state, "exploration-entry")
                }),
                ("analysis-exploration-numeric", |state| {
                    analysis_scene(state, "exploration-numeric")
                }),
                ("analysis-exploration-initialize", |state| {
                    analysis_scene(state, "exploration-initialize")
                }),
                ("analysis-exploration-explore", |state| {
                    analysis_scene(state, "exploration-explore")
                }),
                ("analysis-exploration-verify", |state| {
                    analysis_scene(state, "exploration-verify");
                    state.fixture_select_workstation_folder();
                    state.seed_inbox_drawer_fixture();
                }),
                ("analysis-exploration-publish", |state| {
                    analysis_scene(state, "exploration-publish")
                }),
                ("analysis-intelligence-roadmap", |state| {
                    analysis_scene(state, "exploration-intelligence-roadmap")
                }),
                ("analysis-field-relationships", |state| {
                    analysis_scene(state, "exploration-field-relationships")
                }),
                ("analysis-studio-delivery", |state| {
                    analysis_scene(state, "guided-studio-delivery")
                }),
                ("analysis-studio-atlas", |state| {
                    analysis_scene(state, "studio-atlas")
                }),
                ("analysis-studio-pulse", |state| {
                    analysis_scene(state, "studio-pulse")
                }),
                ("analysis-studio-frontier", |state| {
                    analysis_scene(state, "studio-frontier")
                }),
                ("analysis-studio-synthesis", |state| {
                    analysis_scene(state, "studio-synthesis")
                }),
                ("analysis-studio-products", |state| {
                    weather_scene(state, "overview")
                }),
                ("analysis-studio-discovery", |state| {
                    weather_scene(state, "discovery")
                }),
                ("analysis-studio-products-atlas", |state| {
                    weather_scene(state, "atlas")
                }),
                ("analysis-studio-products-pulse", |state| {
                    weather_scene(state, "pulse")
                }),
                ("analysis-studio-products-frontier", |state| {
                    weather_scene(state, "frontier")
                }),
                ("analysis-studio-products-synthesis", |state| {
                    weather_scene(state, "synthesis")
                }),
                ("analysis-studio-related", |state| {
                    analysis_scene(state, "studio-delivery")
                }),
                ("analysis-studio-combined-fields", |state| {
                    analysis_scene(state, "studio-combined-fields")
                }),
                ("analysis-studio-suppliers", |state| {
                    analysis_scene(state, "guided-studio-suppliers")
                }),
                ("analysis-studio-explore", |state| {
                    analysis_scene(state, "studio-explore")
                }),
                ("analysis-studio-long-text", |state| {
                    analysis_scene(state, "studio-long-text")
                }),
                ("analysis-studio-focus", |state| {
                    analysis_scene(state, "studio-focus")
                }),
                ("analysis-studio-compact-evidence", |state| {
                    analysis_scene(state, "studio-compact-evidence")
                }),
                ("analysis-studio-assistant", analysis_studio_assistant),
                ("analysis-studio-churn", |state| {
                    analysis_scene(state, "guided-studio-churn")
                }),
                ("analysis-exploration-no-finding", |state| {
                    analysis_scene(state, "exploration-no-finding")
                }),
                ("analysis-exploration-reconnecting", |state| {
                    analysis_scene(state, "exploration-reconnecting")
                }),
                ("analysis-build-confirmation", |state| {
                    analysis_scene(state, "build-confirmation")
                }),
                ("analysis-build-edited", |state| {
                    analysis_scene(state, "build-edited")
                }),
                ("analysis-build-invalid", |state| {
                    analysis_scene(state, "build-invalid")
                }),
                ("analysis-build-submitting", |state| {
                    analysis_scene(state, "build-submitting")
                }),
                ("analysis-build-waiting", |state| {
                    analysis_scene(state, "build-waiting")
                }),
                ("analysis-build-running", |state| {
                    analysis_scene(state, "build-running")
                }),
                ("analysis-build-failed", |state| {
                    analysis_scene(state, "build-failed")
                }),
                ("analysis-build-ready", |state| {
                    analysis_scene(state, "build-ready")
                }),
                ("analysis-product-modal", |state| {
                    analysis_scene(state, "product-modal")
                }),
                ("analysis-product-evidence", |state| {
                    analysis_scene(state, "product-evidence")
                }),
                ("analysis-product-graph", |state| {
                    analysis_scene(state, "product-graph")
                }),
                ("analysis-product-change", |state| {
                    analysis_scene(state, "product-change")
                }),
                ("analysis-product-text-review", |state| {
                    analysis_scene(state, "product-text-review-selected")
                }),
                ("analysis-product-spectrum-projection", |state| {
                    analysis_scene(state, "product-spectrum-projection-selected")
                }),
                ("analysis-spectrum", |state| {
                    analysis_scene(state, "spectrum")
                }),
                ("analysis-laboratory", |state| {
                    analysis_scene(state, "laboratory")
                }),
                ("analysis-sentinel", |state| {
                    analysis_scene(state, "sentinel")
                }),
                ("analysis-resolve", |state| analysis_scene(state, "resolve")),
                ("analysis-nexus", |state| analysis_scene(state, "nexus")),
                ("analysis-ensemble", |state| {
                    analysis_scene(state, "ensemble")
                }),
                ("analysis-pulse", |state| analysis_scene(state, "pulse")),
                ("analysis-oracle", |state| analysis_scene(state, "oracle")),
                ("analysis-stage-blocked", |state| {
                    analysis_scene(state, "stage-blocked")
                }),
                ("analysis-inline-evidence", |state| {
                    analysis_scene(state, "inline-evidence")
                }),
                ("analysis-jobs-running", |state| {
                    analysis_scene(state, "jobs-running")
                }),
                ("analysis-jobs-failed", |state| {
                    analysis_scene(state, "jobs-failed")
                }),
                ("analysis-jobs-resource-wait", |state| {
                    analysis_scene(state, "jobs-resource-wait")
                }),
                ("analysis-published", |state| {
                    analysis_scene(state, "published")
                }),
                ("analysis-workstation-status", |state| {
                    analysis_scene(state, "workstation-status");
                    state.workstation_status_checks_open = false;
                    state.fixture_select_workstation_folder();
                    state.seed_inbox_drawer_fixture();
                }),
                ("analysis-workstation-resource-wait", |state| {
                    analysis_scene(state, "workstation-resource-wait")
                }),
                ("analysis-assistant-off", |state| {
                    analysis_scene(state, "assistant-off")
                }),
                ("revamp-inbox", |state| {
                    readiness_scenes::embedded_status_checks(state);
                    state.seed_inbox_drawer_fixture();
                    assert!(state.fixture_open_review_workspace("inbox"));
                }),
                ("revamp-assistant", |state| {
                    inbox_qa_general_starters(state);
                    assert!(state.fixture_open_review_workspace("assistant"));
                }),
                ("studio-vigil-data", |state| {
                    readiness_scenes::embedded_status_checks(state);
                    state.seed_studio_vigil_fixture(false);
                }),
                ("studio-vigil-observation", |state| {
                    readiness_scenes::embedded_status_checks(state);
                    state.seed_studio_vigil_fixture(true);
                }),
                ("studio-bbk-data", |state| {
                    readiness_scenes::embedded_status_checks(state);
                    state.seed_studio_bbk_fixture();
                }),
                ("backend-choice", startup_scenes::folders),
                ("backend-choice-opening", |state| {
                    state.fixture_show_backend_choice();
                }),
                ("backend-choice-matte", |state| {
                    review_appearance(state, startup_scenes::folders, ReviewAppearance::Matte);
                }),
                ("backend-choice-reduced-motion", |state| {
                    state.fixture_show_backend_choice();
                    state.accessibility.fixture_override =
                        Some(fleetworks_desktop::accessibility::FixtureAccessibility {
                            reduced_motion: true,
                            ..Default::default()
                        });
                }),
                ("startup-embedded-registered", |state| {
                    startup_scenes::registered(state, false);
                }),
                ("startup-embedded-registered-reduced-motion", |state| {
                    startup_scenes::registered(state, true);
                }),
                ("startup-embedded-health", startup_scenes::embedded_health),
                ("startup-health-checks-mixed", startup_scenes::mixed_checks),
                (
                    "startup-embedded-health-unavailable",
                    startup_scenes::checks_unavailable,
                ),
                ("workstation-seed-action", |state| {
                    state.set_backend_kind(BackendKind::Local);
                    redesign_scenes::seed(state);
                    state.connection.origin = rune::TextEdit::new("local://embedded");
                    state.page = Page::Workstation;
                    state.seed_startup_bundled_dataset_fixture();
                }),
                ("workstation-index-action", |state| {
                    state.set_backend_kind(BackendKind::Local);
                    redesign_scenes::seed_ready(state);
                    state.connection.origin = rune::TextEdit::new("local://embedded");
                    state.page = Page::Workstation;
                }),
                ("redesign-status", redesign_scenes::status),
                ("redesign-seed", redesign_scenes::seed),
                ("redesign-seed-ready", redesign_scenes::seed_ready),
                (
                    "redesign-seed-invalid-header",
                    redesign_scenes::seed_invalid_header,
                ),
                ("redesign-seed-uploading", redesign_scenes::seed_uploading),
                (
                    "redesign-seed-confirmation",
                    redesign_scenes::seed_confirmation,
                ),
                ("redesign-brain", redesign_scenes::brain),
                ("redesign-tools", redesign_scenes::tools),
                ("redesign-models", redesign_scenes::models),
                ("redesign-jobs", redesign_scenes::jobs),
                ("redesign-setup", redesign_scenes::setup),
                ("setup-embedded-stopped", |state| {
                    redesign_scenes::setup(state);
                    state.backend_kind = BackendKind::Local;
                    state.connection.origin = TextEdit::new("local://embedded");
                }),
                ("pairing-idle", redesign_scenes::pairing_idle),
                ("pairing-waiting", redesign_scenes::pairing_waiting),
                (
                    "pairing-keychain-denied",
                    redesign_scenes::pairing_keychain_denied,
                ),
                ("pairing-denied", redesign_scenes::pairing_denied),
                ("pairing-expired", redesign_scenes::pairing_expired),
                (
                    "pairing-gateway-unavailable",
                    redesign_scenes::pairing_gateway_unavailable,
                ),
                ("pairing-connected", redesign_scenes::pairing_connected),
                ("logs-workstation-loaded", log_scenes::loaded),
                ("logs-run-monitor-review", log_scenes::run_monitor_review),
                ("logs-export-partial", log_scenes::partial_export),
                ("logs-display-cap", log_scenes::display_cap),
                ("logs-cursor-changed", log_scenes::cursor_changed),
                ("logs-cohort-unavailable", log_scenes::cohort_unavailable),
                (
                    "connection-profiles-empty",
                    connection_profile_scenes::empty,
                ),
                (
                    "connection-profiles-saved",
                    connection_profile_scenes::saved,
                ),
                ("connection-profile-add", connection_profile_scenes::add),
                ("connection-profile-edit", connection_profile_scenes::edit),
                (
                    "connection-profile-tested",
                    connection_profile_scenes::tested,
                ),
                (
                    "connection-profile-auth-error",
                    connection_profile_scenes::auth_error,
                ),
                (
                    "connection-profile-save-conflict",
                    connection_profile_scenes::conflict,
                ),
                (
                    "connection-profile-switch-confirm",
                    connection_profile_scenes::dirty_switch,
                ),
                ("catalog", overhaul_scenes::catalog),
                ("catalog-opaque", overhaul_scenes::catalog_opaque),
                ("assistant-open", overhaul_scenes::assistant_open),
                ("assistant-opaque", overhaul_scenes::assistant_opaque),
                ("command-panel", overhaul_scenes::command_panel),
                (
                    "command-panel-opaque",
                    overhaul_scenes::command_panel_opaque,
                ),
                ("appearance-native", appearance_scenes::satin),
                ("appearance-matte", appearance_scenes::matte),
                (
                    "appearance-reduced-motion",
                    appearance_scenes::reduced_motion,
                ),
                ("appearance-material-fallback", appearance_scenes::fallback),
                ("setup-connected-embedded", setup_connected_embedded),
                ("setup-connected-distributed", setup_connected_distributed),
                ("setup-connected-distributed-advanced-collapsed", |state| {
                    setup_connected_distributed(state);
                    state.setup_advanced_open = false;
                }),
                ("inbox-drawer", inbox),
                ("inbox-import-recovery", |state| {
                    analysis_scene(state, "inbox-import-recovery")
                }),
                ("inbox-qa-off-embedded", |state| {
                    inbox_qa_off(state, BackendKind::Local);
                }),
                ("inbox-qa-off-distributed", |state| {
                    inbox_qa_off(state, BackendKind::Remote);
                }),
                ("inbox-qa-ready", inbox_qa_ready),
                (
                    "inbox-qa-explain-notification",
                    inbox_qa_explain_notification,
                ),
                ("inbox-qa-pending", |state| {
                    inbox_qa_turn(state, QaTurnState::Running, None, None);
                }),
                ("inbox-qa-queued", |state| {
                    inbox_qa_turn(state, QaTurnState::Queued, None, None);
                }),
                ("inbox-qa-working", |state| {
                    inbox_qa_turn(
                        state,
                        QaTurnState::Running,
                        Some(QaTurnStage::Working),
                        None,
                    );
                }),
                ("inbox-qa-thinking", |state| {
                    inbox_qa_turn(
                        state,
                        QaTurnState::Running,
                        Some(QaTurnStage::Thinking),
                        None,
                    );
                }),
                ("inbox-qa-writing", |state| {
                    inbox_qa_writing(state);
                    state.fixture_open_inbox_chat_popout();
                }),
                ("inbox-qa-writing-matte", |state| {
                    review_appearance(state, inbox_qa_writing, ReviewAppearance::Matte);
                    state.fixture_open_inbox_chat_popout();
                }),
                ("inbox-qa-writing-reduced-motion", |state| {
                    review_appearance(state, inbox_qa_writing, ReviewAppearance::ReducedMotion);
                    state.fixture_open_inbox_chat_popout();
                }),
                ("inbox-qa-trace-writing", |state| {
                    inbox_qa_writing(state);
                    state.fixture_show_inbox_qa_trace();
                }),
                ("inbox-qa-trace-answered", inbox_qa_answer_trace),
                ("inbox-qa-math-trace", inbox_qa_math_trace),
                ("inbox-qa-trace-matte", |state| {
                    review_appearance(state, inbox_qa_answer_trace, ReviewAppearance::Matte);
                }),
                ("inbox-qa-trace-reduced-motion", |state| {
                    review_appearance(
                        state,
                        inbox_qa_answer_trace,
                        ReviewAppearance::ReducedMotion,
                    );
                }),
                ("inbox-qa-history-unavailable", |state| {
                    inbox_qa_turn(
                        state,
                        QaTurnState::InsufficientContext,
                        None,
                        Some(QaTurnLimitation::CapabilityUnavailable),
                    );
                }),
                ("inbox-qa-answered", |state| {
                    inbox_qa_answered(state);
                    state.fixture_enable_guided_inbox();
                }),
                ("inbox-qa-measurement", inbox_qa_measurement),
                ("inbox-qa-sources", inbox_qa_answered),
                ("inbox-qa-job-follow-up", inbox_qa_job_follow_up),
                ("inbox-qa-stopped", inbox_qa_stopped),
                ("inbox-qa-stopped-restored", |state| {
                    inbox_qa_turn(state, QaTurnState::Canceled, None, None);
                }),
                ("inbox-qa-evidence-expired", inbox_qa_evidence_expired),
                ("inbox-qa-busy-retry", inbox_qa_busy_retry),
                ("inbox-qa-job-expired-worker-failed", |state| {
                    inbox_qa_job_recovery(state, Some(QaTurnLimitation::ObservationExpired), true);
                }),
                ("inbox-qa-job-expired-retry", |state| {
                    inbox_qa_job_recovery(state, Some(QaTurnLimitation::ObservationExpired), false);
                }),
                ("inbox-qa-job-unverified-retry", |state| {
                    inbox_qa_job_recovery(state, None, false);
                }),
                ("inbox-qa-thread-preview", |state| {
                    inbox_qa_thread_scene(state, InboxQaThreadScene::Preview);
                }),
                ("inbox-qa-thread-conversation", |state| {
                    inbox_qa_thread_scene(state, InboxQaThreadScene::Conversation);
                }),
                ("inbox-qa-shortcut-thread", |state| {
                    inbox_qa_thread_scene(state, InboxQaThreadScene::Shortcut);
                }),
                ("inbox-qa-thread-collapsed", |state| {
                    inbox_qa_thread_scene(state, InboxQaThreadScene::Conversation);
                }),
                ("inbox-qa-thread-reopened", |state| {
                    inbox_qa_thread_scene(state, InboxQaThreadScene::Conversation);
                }),
                ("inbox-qa-thread-list", |state| {
                    inbox_qa_thread_scene(state, InboxQaThreadScene::List);
                }),
                ("inbox-qa-general-starters", inbox_qa_general_starters),
                ("review-shared-inbox", review_shared_inbox),
                ("review-general-assistant", review_general_assistant),
                ("review-attached-assistant", review_attached_assistant),
                ("review-assistant-failure", review_assistant_failure),
                ("inbox-qa-long-citations", inbox_qa_long_citations),
                ("inbox-qa-general-collapsed", inbox_qa_general_thread_scene),
                ("inbox-qa-threads-open-from-strip", |state| {
                    inbox_qa_thread_scene(state, InboxQaThreadScene::Conversation);
                }),
                ("inbox-qa-thread-delete-confirm", |state| {
                    inbox_qa_thread_scene(state, InboxQaThreadScene::List);
                }),
                ("inbox-qa-pack-missing", |state| {
                    inbox_qa_unavailable(state, QaAvailabilityReason::PackMissing);
                }),
                ("inbox-qa-pack-invalid", |state| {
                    inbox_qa_unavailable(state, QaAvailabilityReason::PackInvalid);
                }),
                ("inbox-qa-sandbox-unsupported", |state| {
                    inbox_qa_unavailable(state, QaAvailabilityReason::SandboxUnsupported);
                }),
                ("inbox-qa-worker-start-failed", |state| {
                    inbox_qa_unavailable(state, QaAvailabilityReason::WorkerStartFailed);
                }),
                ("gateway-qa-sandbox-unsupported", |state| {
                    inbox_qa_unavailable(state, QaAvailabilityReason::SandboxUnsupported);
                    state.fixture_show_gateway_qa_details();
                }),
                (
                    "workstation-status-healthy",
                    readiness_scenes::workstation_healthy,
                ),
                ("workstation-status-priority", |state| {
                    readiness_scenes::mixed_status_checks(state);
                    state.workstation_status_checks_open = true;
                }),
                ("workstation-status-checks-mixed", workstation_status),
                (
                    "workstation-status-checks-progress",
                    redesign_scenes::status_in_progress,
                ),
                ("workstation-settings-backend", |state| {
                    workstation_status(state);
                    state.fixture_show_workstation_settings();
                }),
                ("workstation-settings-backend-matte", |state| {
                    review_appearance(state, workstation_status, ReviewAppearance::Matte);
                    state.fixture_show_workstation_settings();
                }),
                ("actor-seed-wizard", |state| {
                    redesign_scenes::seed(state);
                    state.seed_startup_bundled_dataset_fixture();
                    state.fixture_show_actor_seed_wizard();
                }),
                ("actor-seed-wizard-review", |state| {
                    redesign_scenes::seed_confirmation(state);
                    let dataset = state
                        .maintenance
                        .selected_dataset
                        .clone()
                        .expect("validated fixture dataset");
                    let mut upload = DatasetUpload::new(dataset, 300);
                    upload.row_count = Some(3);
                    state.maintenance.upload = Load::Ready(upload);
                    state.fixture_show_actor_seed_wizard();
                }),
                ("workstation-status-compact", |state| {
                    workstation_status(state);
                    state.workstation_status_checks_open = false;
                }),
                ("workstation-settings", workstation_settings),
                ("workstation-resources", |state| {
                    registered(state);
                    state.fixture_show_resource_settings();
                }),
                ("workstation-resources-applying", |state| {
                    registered(state);
                    state.fixture_show_applying_resource_settings();
                }),
                ("workstation-settings-assistant", |state| {
                    assistant_settings(state, QaPhase::Ready);
                }),
                ("workstation-settings-compute-off", |state| {
                    assistant_settings(state, QaPhase::Off);
                }),
                ("workstation-settings-assistant-provisioning", |state| {
                    assistant_settings(state, QaPhase::Starting);
                }),
                ("workstation-settings-assistant-pack-error", |state| {
                    assistant_settings(state, QaPhase::Unavailable);
                }),
                ("toolbar-telemetry-populated", toolbar_telemetry_populated),
                ("tools-catalog-ready-matte", |state| {
                    review_appearance(state, tools_ready, ReviewAppearance::Matte);
                }),
                ("models-ready-matte", |state| {
                    review_appearance(state, models_ready, ReviewAppearance::Matte);
                }),
                ("workstation-status-checks-mixed-matte", |state| {
                    review_appearance(state, workstation_status, ReviewAppearance::Matte);
                    state.fixture_show_connection_actions();
                }),
                ("workstation-status-checks-mixed-reduced-motion", |state| {
                    review_appearance(state, workstation_status, ReviewAppearance::ReducedMotion);
                    state.fixture_show_connection_actions();
                }),
                ("inbox-drawer-matte", |state| {
                    review_appearance(state, inbox, ReviewAppearance::Matte);
                }),
                ("inbox-drawer-reduced-motion", |state| {
                    review_appearance(state, inbox, ReviewAppearance::ReducedMotion);
                }),
                ("command-panel-reduced-motion", |state| {
                    review_appearance(
                        state,
                        overhaul_scenes::command_panel,
                        ReviewAppearance::ReducedMotion,
                    );
                }),
                ("setup-connected-embedded-matte", |state| {
                    review_appearance(state, setup_connected_embedded, ReviewAppearance::Matte);
                }),
                ("setup-connected-embedded-reduced-motion", |state| {
                    review_appearance(
                        state,
                        setup_connected_embedded,
                        ReviewAppearance::ReducedMotion,
                    );
                }),
                ("setup-connected-distributed-matte", |state| {
                    review_appearance(state, setup_connected_distributed, ReviewAppearance::Matte);
                }),
                ("setup-connected-distributed-reduced-motion", |state| {
                    review_appearance(
                        state,
                        setup_connected_distributed,
                        ReviewAppearance::ReducedMotion,
                    );
                }),
                ("tool-provider-keys-matte", tool_provider_keys_matte),
                (
                    "tool-provider-keys-reduced-motion",
                    tool_provider_keys_reduced_motion,
                ),
                ("atlas-provider-keys-matte", tool_provider_keys_matte),
                (
                    "atlas-provider-keys-reduced-motion",
                    tool_provider_keys_reduced_motion,
                ),
                ("workstation-settings-matte", |state| {
                    review_appearance(state, workstation_settings, ReviewAppearance::Matte);
                }),
                ("workstation-settings-reduced-motion", |state| {
                    review_appearance(state, workstation_settings, ReviewAppearance::ReducedMotion);
                }),
                ("workstation-observed", readiness_scenes::observed),
                ("workstation-connecting", readiness_scenes::connecting),
                ("workstation-unsupported", readiness_scenes::unsupported),
                ("workstation-stale", readiness_scenes::stale),
                ("workstation-checks-error", readiness_scenes::checks_error),
                (
                    "workstation-permission-denied",
                    readiness_scenes::permission_denied,
                ),
                ("workstation-partial-seed", readiness_scenes::partial_seed),
                (
                    "maintenance-partial-seed-progress",
                    readiness_scenes::partial_seed_progress,
                ),
                (
                    "maintenance-running-seed-progress",
                    readiness_scenes::running_seed_progress,
                ),
                (
                    "maintenance-paused-seed-progress",
                    readiness_scenes::paused_seed_progress,
                ),
                (
                    "workstation-bert-verified",
                    readiness_scenes::inference_verified,
                ),
                (
                    "workstation-inference-unverified",
                    readiness_scenes::inference_unverified,
                ),
                (
                    "workstation-inference-error",
                    readiness_scenes::inference_error,
                ),
                ("workstation-offline", |state| {
                    state.page = Page::Workstation
                }),
                // Existing workflow selectors capture supported native replacements.
                ("atlas-offline", |state| state.page = Page::Workstation),
                ("atlas-articles-ready", redesign_scenes::status),
                (
                    "atlas-prerequisites",
                    readiness_scenes::inference_unverified,
                ),
                ("atlas-provider-keys", redesign_scenes::tool_provider_keys),
                ("tool-provider-keys", redesign_scenes::tool_provider_keys),
                ("data-landing", |state| {
                    registered(state);
                    state.page = Page::Brain;
                }),
                ("brain-search-ready", brain_ready),
                ("brain-dossier", brain_dossier),
                ("brain-connections", |state| {
                    brain_dossier(state);
                    state.brain_facet = app::DossierFacet::Associations;
                }),
                ("brain-connections-long-text", |state| {
                    brain_dossier(state);
                    state.brain_facet = app::DossierFacet::Associations;
                    if let Load::Ready(actor) = &mut state.brain.dossier {
                        actor.display_name = "MetroHarborInfrastructure".repeat(5);
                        actor.claims[0].node.label = "ForeshoreRehabilitationPermit".repeat(5);
                        actor.claims[0].node.id = "0123456789ABCDEF".repeat(8);
                    }
                }),
                ("brain-timeline", |state| {
                    brain_dossier(state);
                    state.brain_facet = app::DossierFacet::Timeline;
                }),
                ("brain-search-indexing", |state| {
                    brain_ready(state);
                    if let Load::Ready(response) = &mut state.brain.results {
                        response.index.state = IndexState::Indexing;
                    }
                }),
                ("brain-search-error", |state| {
                    brain_ready(state);
                    state.brain.results = Load::Failed(
                        "Synthetic search unavailable; retry when the gateway recovers.".into(),
                    );
                }),
                ("tools-offline", |state| state.page = Page::Tools),
                ("tools-catalog-ready", tools_ready),
                ("vault-keys-ready", vault_ready),
                ("tools-submit-preview", submission_scenes::tools_preview),
                ("tools-result-ready", submission_scenes::tools_result),
                ("tools-submission-shared", submission_scenes::tools_shared),
                ("tools-result-error", submission_scenes::tools_result_error),
                ("models-setup", |state| state.page = Page::Models),
                ("models-ready", models_ready),
                ("models-edit-preview", model_edit_preview),
                ("profile-setup", |state| state.page = Page::Profile),
                ("profile-ready", profile_ready),
                ("profile-export-confirm", |state| {
                    profile_ready(state);
                    state.preview_profile_export();
                }),
                ("profile-import-confirm", |state| {
                    profile_ready(state);
                    state.transfer.confirmation = Some(TransferConfirmation::Import {
                        expected_revision: 7,
                        origin_revision: state.origin_revision(),
                        file_name: "synthetic-profile.json".into(),
                        bytes: synthetic_portable(),
                    });
                }),
                ("workspaces-offline", |state| state.page = Page::Workspaces),
                ("workspaces-ready", workspaces_ready),
                ("registration-ready", registered),
                ("maintenance-preview", maintenance_preview),
                ("jobs-offline", |state| state.page = Page::Jobs),
                ("jobs-ready", jobs_ready),
                ("jobs-assistant-explain", jobs_assistant_explain),
                ("inbox-notice-actions-starting", |state| {
                    inbox_notice_actions(state, QaPhase::Starting);
                }),
                ("inbox-notice-actions", |state| {
                    inbox_notice_actions(state, QaPhase::Ready);
                }),
                ("jobs-grouped-list", |state| {
                    jobs_scenes::grouped_list(state);
                    state.fixture_select_workstation_folder();
                    state.seed_inbox_drawer_fixture();
                }),
                ("run-monitor", jobs_scenes::run_monitor),
                ("jobs-filters-ready", jobs_scenes::filters_ready),
                ("jobs-page-two", jobs_scenes::page_two),
                ("jobs-no-matches", jobs_scenes::no_matches),
                ("jobs-page-expired", jobs_scenes::expired),
                ("jobs-permission-required", jobs_scenes::permission_required),
                ("jobs-query-loading", jobs_scenes::loading),
                ("jobs-query-error", jobs_scenes::error),
                ("jobs-status-only", jobs_scenes::status_only),
                ("job-cancel-available", job_action_scenes::cancel_available),
                ("job-cancel-preview", job_action_scenes::cancel_preview),
                ("job-stop-available", job_action_scenes::stop_available),
                ("job-stop-preview", job_action_scenes::stop_preview),
                ("job-stop-receipt", job_action_scenes::stop_receipt),
                (
                    "job-stop-seed-preview",
                    job_action_scenes::stop_seed_preview,
                ),
                (
                    "job-stop-seed-receipt",
                    job_action_scenes::stop_seed_receipt,
                ),
                ("job-resume-preview", job_action_scenes::resume_preview),
                ("job-resume-receipt", job_action_scenes::resume_receipt),
                (
                    "job-cancel-paused-preview",
                    job_action_scenes::cancel_paused_preview,
                ),
                ("job-delete-available", job_action_scenes::delete_available),
                ("job-delete-preview", job_action_scenes::delete_preview),
                (
                    "job-delete-cancelled-preview",
                    job_action_scenes::delete_cancelled_preview,
                ),
                ("job-delete-receipt", job_action_scenes::delete_receipt),
                ("job-retry-preview", job_action_scenes::retry_preview),
                ("job-cancel-receipt", job_action_scenes::cancel_receipt),
                ("job-retry-receipt", job_action_scenes::retry_receipt),
                ("workspace-rebind-preview", lifecycle_scenes::rebind_preview),
                (
                    "workspace-rebind-uncertain",
                    lifecycle_scenes::rebind_uncertain,
                ),
                (
                    "workspace-retirement-pending",
                    lifecycle_scenes::retirement_pending,
                ),
                ("workspace-trash-recovery", lifecycle_scenes::trash_recovery),
                (
                    "jobs-legacy-classifier-result",
                    lifecycle_scenes::legacy_classifier_result,
                ),
                ("maintenance-seed-result", lifecycle_scenes::seed_result),
                ("jobs-shared-status", |state| {
                    jobs_ready(state);
                    if let Load::Ready(detail) = &mut state.backend.detail {
                        detail.private_details_available = false;
                        detail.job.private_details_available = false;
                        detail.job.status_only = true;
                    }
                    state.backend.logs = Load::Ready(JobLogs {
                        rows: Vec::new(),
                        available: false,
                        reason: Some("Shared private logs unavailable".into()),
                    });
                }),
            ],
            ..app::spec()
        });
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn main() {
    native::run();
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn main() -> anyhow::Result<()> {
    anyhow::bail!(
        "The native fixture requires a macOS or Linux Rune renderer; this host cannot provide native fixture evidence."
    )
}
