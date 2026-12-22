//! Same-shell geometry and state assertions for explicit fixture preferences.

use fleetworks_contracts::connect::RegistrationReceipt;
use fleetworks_contracts::readiness::ReadinessCheck;
use fleetworks_contracts::readiness::ReadinessCheckId;
use fleetworks_contracts::readiness::ReadinessState;
use fleetworks_contracts::readiness::WorkstationReadiness;
use rune::Env;
use rune::Key;
use rune::KeyEvent;
use rune::Mods;
use rune::Runtime;

use crate::accessibility::FixtureAccessibility;
use crate::app;
use crate::app::Load;
use crate::app::Page;
use crate::app::State;
use crate::workspace_navigation::WorkspaceRoute;

fn runtime(page: Page, preferences: FixtureAccessibility) -> Runtime<State> {
    let mut state = State::fixture();
    state.page = page;
    state.accessibility.fixture_override = Some(preferences);
    Runtime::new(
        state,
        app::view,
        (1280.0, 800.0),
        Env {
            system_dark: true,
            scale: 1.0,
        },
    )
}

#[test]
fn shell_keeps_context_rail_beside_the_workspace_and_settings_access() {
    for width in [1440.0, 640.0] {
        for page in [Page::Workstation, Page::Brain, Page::Jobs] {
            let mut state = crate::tests::registered_fixture();
            state.page = page;
            let mut runtime = Runtime::new(
                state,
                app::view,
                (width, 800.0),
                Env {
                    system_dark: true,
                    scale: 1.0,
                },
            );
            runtime.frame(0.0);
            runtime.frame(1.0 / 60.0);
            let rail = runtime.presented("context-rail").unwrap().0;
            let page = runtime.presented("page-content").unwrap().0;
            let workspace = runtime.presented("workspace-body").unwrap().0;
            assert!((rail[2] - 54.0).abs() < 0.5);
            assert!((page[2] + rail[2] - workspace[2]).abs() < 0.5);
            assert!(runtime.find("open-workstation-settings").is_some());
            assert!(runtime.find("nav-today").is_some());
        }
    }
}

#[test]
fn material_and_matte_keep_actual_toolbar_and_navigation_hit_bounds_on_all_pages() {
    let disconnected_satin = runtime(Page::Workstation, FixtureAccessibility::default());
    let disconnected_matte = runtime(
        Page::Workstation,
        FixtureAccessibility {
            reduced_transparency: true,
            matte_fallback: true,
            ..FixtureAccessibility::default()
        },
    );
    for mut rt in [disconnected_satin, disconnected_matte] {
        rt.frame(0.0);
        assert!(rt.find("nav-today").is_some());
        assert!(rt.find("nav-studio").is_some());
        assert!(rt.find("nav-actors").is_some());
        assert!(rt.find(crate::views::WORKSTATION_FOLDER_TOGGLE).is_some());
        assert!(rt
            .find(crate::views::WORKSTATION_CONNECTION_TOGGLE)
            .is_none());
    }

    let connected_runtime = |page: Page, preferences: FixtureAccessibility| {
        let mut state = crate::tests::registered_fixture();
        state.page = page;
        state.accessibility.fixture_override = Some(preferences);
        Runtime::new(
            state,
            app::view,
            (1280.0, 800.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        )
    };
    for page in Page::ALL {
        let mut satin = connected_runtime(page, FixtureAccessibility::default());
        let mut matte = connected_runtime(
            page,
            FixtureAccessibility {
                reduced_transparency: true,
                matte_fallback: true,
                ..FixtureAccessibility::default()
            },
        );
        satin.frame(0.0);
        matte.frame(0.0);
        assert!(satin.find("nav-seed").is_none());
        assert!(matte.find("nav-seed").is_none());
        let route = WorkspaceRoute::from_page(page);
        let page_tab = if WorkspaceRoute::SYSTEM.contains(&route) {
            "workspace-areas".to_owned()
        } else {
            format!("nav-{}", route.key())
        };
        for key in ["inbox-toggle", "nav-today", "suite-workstation", &page_tab] {
            let satin_box = satin
                .presented(key)
                .unwrap_or_else(|| panic!("{key} missing on {page:?} in satin mode"));
            let matte_box = matte
                .presented(key)
                .unwrap_or_else(|| panic!("{key} missing on {page:?} in matte mode"));
            assert_eq!(
                satin_box, matte_box,
                "{key} paint mode cannot alter geometry or opacity on {page:?}"
            );
        }
        assert_eq!(
            satin.accessibility_json(),
            matte.accessibility_json(),
            "material changes no accessible names, roles or selected state"
        );
    }
}

#[test]
fn real_rune_reduced_motion_survives_fixture_false_and_fixture_true_reaches_runtime() {
    let mut inherited = runtime(Page::Workstation, FixtureAccessibility::default());
    inherited.set_system_reduced_motion(true);
    inherited.frame(0.0);
    assert!(
        inherited.reduced_motion,
        "an actual host preference cannot be disabled by a fixture false"
    );
    let mut forced = runtime(
        Page::Workstation,
        FixtureAccessibility {
            reduced_motion: true,
            ..FixtureAccessibility::default()
        },
    );
    forced.frame(0.0);
    assert!(
        forced.reduced_motion,
        "explicit fixture preference must reach Rune's actual motion gate"
    );
}

fn set_scoped_readiness(state: &mut State, observed: &str, checks: Vec<ReadinessCheck>) {
    let context = state
        .registration
        .context
        .as_ref()
        .expect("fixture context");
    let mut readiness =
        WorkstationReadiness::new(context.deployment_id.clone(), observed.to_owned(), checks);
    readiness.registration = Some(RegistrationReceipt::new(
        context.deployment_id.clone(),
        context.workstation_id.clone(),
        context.registration_id.clone(),
        context.workstation_ip,
        context.registration_revision,
    ));
    state.readiness = Load::Ready(readiness);
    state.readiness_received_at = Some(state.clock);
}

#[test]
fn actual_readiness_view_distinguishes_stale_ready_and_unverified_inference() {
    for (size, wide) in [((880.0, 800.0), false), ((1280.0, 800.0), true)] {
        assert_actual_readiness_view(size, wide);
    }
}

fn assert_actual_readiness_view(size: (f32, f32), wide: bool) {
    let mut state = crate::tests::registered_fixture();
    state.page = Page::Workstation;
    state.accessibility.fixture_override = Some(FixtureAccessibility::default());
    state.workstation_status_checks_open = false;
    let mut runtime = Runtime::new(
        state,
        app::view,
        size,
        Env {
            system_dark: true,
            scale: 1.0,
        },
    );
    let ready = ReadinessCheck::new(
        ReadinessCheckId::Gateway,
        ReadinessState::Ready,
        "previous_observation".into(),
        "Synthetic previous gateway check".into(),
        "2026-01-01T00:00:00Z".into(),
    );
    let mut inference = ReadinessCheck::new(
        ReadinessCheckId::ClassifierInference,
        ReadinessState::Unknown,
        "inference_not_observed".into(),
        "No real inference receipt observed".into(),
        "2026-01-01T00:00:00Z".into(),
    );
    inference.fresh_for_ms = 30_000;
    set_scoped_readiness(
        &mut runtime.state,
        "2026-01-01T00:00:00Z",
        vec![ready, inference],
    );
    runtime.reduced_motion = true;
    runtime.frame(0.0);
    assert!(runtime.find("readiness-trigger-gateway").is_none());
    assert_eq!(runtime.find("today-check-summary").is_some(), !wide);
    assert_eq!(runtime.find("today-service-health").is_some(), wide);

    let (x, y) = runtime
        .find("today-health-details")
        .expect("Today health details");
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.frame(1.0 / 60.0);
    assert!(runtime.find("readiness-trigger-gateway").is_some());
    assert!(runtime
        .find("readiness-trigger-classifier_inference")
        .is_some());
    runtime.update(|_, tx| tx.focus("today-health-details", true));
    runtime.frame(2.0 / 60.0);
    assert!(runtime.elements().iter().any(|element| {
        element.focused && element.key.as_deref() == Some("today-health-details")
    }));
    let space = || KeyEvent {
        key: Key::Text(" ".into()),
        mods: Mods::default(),
    };
    runtime.key(space());
    runtime.frame(3.0 / 60.0);
    let collapsed = runtime.accessibility_json().to_string();
    assert!(collapsed.contains("Health · Checks unresolved"));
    if wide {
        assert!(runtime.elements().iter().any(|element| {
            element.path.contains("/today-check-gateway/")
                && element.text.as_deref() == Some("Stale")
                && element.visible[3] > 0.0
        }));
    } else {
        assert!(collapsed.contains("0 of 2 checks ready"));
        assert!(collapsed.contains("Gateway · Stale"));
    }
    assert!(runtime.find("readiness-trigger-gateway").is_none());
    runtime.key(space());
    runtime.frame(4.0 / 60.0);

    let tree = runtime.accessibility_json().to_string();
    let unsynced_glyph = runtime
        .elements()
        .into_iter()
        .find(|element| element.key.as_deref() == Some("readiness-unsynced-gateway"))
        .expect("unsynced glyph for the last gateway observation");
    assert!(unsynced_glyph.visible[2] > 0.0 && unsynced_glyph.visible[3] > 0.0);
    assert!(runtime.find("today-check-summary").is_none());
    assert!(runtime.find("today-service-health").is_none());
    assert!(tree.contains("Gateway: Last ready"));
    assert!(tree.contains("Gateway observation unsynced."));
    assert!(!tree.contains("Gateway: Ready"));
    assert!(!tree.contains("Synthetic previous gateway check"));
    assert!(tree.contains("Atlas BERT inference: Unknown"));
    assert!(!tree.contains("Atlas BERT inference: Ready"));
    assert!(!tree.contains("Atlas BERT inference: Passed"));
    assert!(
        runtime.state.intents.is_empty(),
        "opening status never starts maintenance or inference"
    );

    runtime.update(|state, _| {
        state.connection.status = crate::connection::ConnectionStatus::Disconnected;
    });
    runtime.frame(5.0 / 60.0);
    let offline = runtime.accessibility_json().to_string();
    assert!(!offline.contains("today-check-summary"));
    assert!(offline.contains("Health · Backend offline"));
    assert!(runtime.find("today-setup").is_some());
    assert!(!offline.contains("Gateway: Last ready"));
    assert!(!offline.contains("Atlas BERT inference"));
    assert!(runtime.find("readiness-status-table").is_none());
}

#[test]
fn health_shows_only_applicable_observations_and_keeps_real_failures() {
    use fleetworks_workstation::native::BackendKind;

    let observed = "2026-01-01T00:00:00Z";
    let check = move |id, state, reason: &str| {
        let mut check =
            ReadinessCheck::new(id, state, reason.into(), String::new(), observed.into());
        check.fresh_for_ms = 30_000;
        check
    };
    for (backend, size, show_unknown) in [
        (BackendKind::Local, (640.0, 480.0), false),
        (BackendKind::Remote, (1280.0, 800.0), true),
    ] {
        let mut state = crate::tests::registered_fixture();
        state.backend_kind = backend;
        state.workstation_status_checks_open = true;
        set_scoped_readiness(
            &mut state,
            observed,
            vec![
                check(
                    ReadinessCheckId::Gateway,
                    ReadinessState::Ready,
                    "gateway_reachable",
                ),
                check(
                    ReadinessCheckId::Jobs,
                    ReadinessState::Unknown,
                    "owner_not_configured",
                ),
                check(
                    ReadinessCheckId::Control,
                    ReadinessState::NotApplicable,
                    "distributed_service_only",
                ),
            ],
        );
        let mut runtime = Runtime::new(
            state,
            app::view,
            size,
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.frame(0.0);
        let tree = runtime.accessibility_json().to_string();
        let health = if show_unknown {
            "Checks unresolved"
        } else {
            "Workstation ready"
        };
        assert!(tree.contains(&format!("Health · {health}")));
        assert!(tree.contains("Gateway: Ready"));
        assert_eq!(tree.contains("Jobs: Unknown"), show_unknown);
        assert_eq!(
            runtime.find("readiness-trigger-jobs").is_some(),
            show_unknown
        );
        assert!(runtime.find("readiness-trigger-control").is_none());
        let assert_diagnostic_health = |runtime: &mut Runtime<State>, label: &str| {
            runtime.update(|state, _| state.fixture_show_workstation_settings());
            runtime.frame(0.02);
            assert!(runtime.elements().iter().any(|element| {
                !element.exiting
                    && element.path.contains("/workstation-connection-details/")
                    && element.text.as_deref() == Some(label)
            }));
            runtime.update(|state, _| state.close_workstation_settings());
            runtime.frame(0.02);
        };
        assert_diagnostic_health(&mut runtime, health);

        runtime.update(move |state, _| {
            let Load::Ready(readiness) = &mut state.readiness else {
                panic!("expected scoped fixture readiness");
            };
            readiness.checks.extend([
                check(
                    ReadinessCheckId::Brain,
                    ReadinessState::NotReady,
                    "process_not_ready",
                ),
                check(
                    ReadinessCheckId::ClassifierInference,
                    ReadinessState::Unknown,
                    "model_unverified",
                ),
            ]);
        });
        runtime.frame(0.1);
        let tree = runtime.accessibility_json().to_string();
        assert!(tree.contains("Brain: Failed"));
        assert!(tree.contains("Atlas BERT inference: Unknown"));
        assert!(tree.contains("Health · Service failure"));
        assert!(runtime.find("readiness-critical").is_none());
        assert_diagnostic_health(&mut runtime, "Service failure");

        runtime.update(|state, _| {
            let Load::Ready(readiness) = &mut state.readiness else {
                panic!("expected scoped fixture readiness");
            };
            readiness
                .checks
                .retain(|check| check.state == ReadinessState::NotApplicable);
        });
        runtime.frame(0.2);
        let tree = runtime.accessibility_json().to_string();
        assert!(tree.contains("Health · Health unchecked"));
        assert!(tree.contains("No applicable status checks"));
        assert!(runtime.find("readiness-status-table").is_none());
        assert_diagnostic_health(&mut runtime, "Health unchecked");

        runtime.update(|state, _| {
            state.set_backend_kind(if show_unknown {
                BackendKind::Local
            } else {
                BackendKind::Remote
            });
        });
        runtime.frame(0.3);
        assert!(matches!(runtime.state.readiness, Load::Idle));
        assert!(runtime.find("readiness-status-table").is_none());
    }
}

#[test]
fn material_and_matte_preserve_interactive_hit_bounds_and_a11y_on_status_and_seed() {
    use crate::workstation_dashboard::HostMetrics;

    let metrics = HostMetrics {
        cpu_percent: Some(38.4),
        memory_percent: Some(54.2),
        disk_percent: Some(67.0),
        network_kbps: None,
        platform: Some("linux/x86_64".into()),
        chipset: None,
    };

    for (page, keys) in [
        (
            Page::Workstation,
            vec![
                "nav-today",
                "today-health-details",
                "workstation-folder-toggle",
                "workstation-folder-choose",
                "workstation-connection-embedded",
                "workstation-connection-distributed",
            ],
        ),
        (
            Page::Seed,
            vec![
                "maintenance-refresh",
                "maintenance-seed",
                "maintenance-reindex",
            ],
        ),
    ] {
        let build_runtime = |preferences: FixtureAccessibility| {
            let mut state = crate::tests::registered_fixture();
            state.page = page;
            state.accessibility.fixture_override = Some(preferences);
            state.host_metrics = Load::Ready(metrics.clone());
            state.readiness = Load::Ready(WorkstationReadiness::new(
                "synthetic-deployment".into(),
                "2026-01-01T00:00:00Z".into(),
                vec![ReadinessCheck::new(
                    ReadinessCheckId::Gateway,
                    ReadinessState::Ready,
                    "ok".into(),
                    "Gateway probe ok".into(),
                    "2026-01-01T00:00:00Z".into(),
                )],
            ));
            state.readiness_received_at = Some(0.0);
            Runtime::new(
                state,
                app::view,
                (1280.0, 800.0),
                Env {
                    system_dark: true,
                    scale: 1.0,
                },
            )
        };

        let mut satin = build_runtime(FixtureAccessibility::default());
        let mut matte = build_runtime(FixtureAccessibility {
            reduced_transparency: true,
            matte_fallback: true,
            ..FixtureAccessibility::default()
        });
        satin.frame(0.0);
        matte.frame(0.0);
        if page == Page::Workstation {
            let alpha = |runtime: &Runtime<State>, key: &str| {
                runtime
                    .elements()
                    .into_iter()
                    .find(|element| element.key.as_deref() == Some(key))
                    .unwrap_or_else(|| panic!("expected {key}"))
                    .fill
                    .a
            };
            let switcher = crate::views::WORKSTATION_FOLDER_TOGGLE;
            let satin_alpha = alpha(&satin, switcher);
            assert!(satin_alpha > 0.0 && satin_alpha < 1.0);
            assert_eq!(alpha(&matte, switcher), 1.0);
            for runtime in [&mut satin, &mut matte] {
                assert!(runtime.find("workstation-status-actions").is_none());
                runtime.set_system_reduced_motion(true);
                let (x, y) = runtime.find(switcher).expect("Workstation switcher");
                runtime.pointer_down(x, y);
                runtime.pointer_up(x, y);
                runtime.frame(0.25);
                assert!(runtime.find("workstation-status-actions").is_some());
                assert!(runtime.find("workstation-connection-toggle").is_none());
            }
            let satin_panel = alpha(&satin, "workstation-status-actions");
            assert!(satin_panel > 0.0 && satin_panel < 1.0);
            assert_eq!(alpha(&matte, "workstation-status-actions"), 1.0);
        }

        for key in keys {
            let interactive_bounds = |runtime: &Runtime<State>| {
                let path = format!("/{key}");
                runtime
                    .elements()
                    .into_iter()
                    .find(|element| {
                        !element.exiting
                            && (element.key.as_deref() == Some(key)
                                || element.path.ends_with(&path))
                    })
                    .map(|element| (element.rect, element.opacity))
                    .unwrap_or_else(|| panic!("expected {key} on {page:?}"))
            };
            assert_eq!(
                interactive_bounds(&satin),
                interactive_bounds(&matte),
                "{key} paint mode cannot alter geometry on {page:?}"
            );
        }
        assert_eq!(
            satin.accessibility_json(),
            matte.accessibility_json(),
            "matte parity must preserve accessible names, roles, and states on {page:?}"
        );
    }
}

#[test]
fn primary_actions_and_navigation_preserve_contrast() {
    use crate::theme::*;
    let luminance = |name| {
        let color = hex(name);
        0.2126 * color.r + 0.7152 * color.g + 0.0722 * color.b
    };
    let contrast = |light, dark| (luminance(light) + 0.05) / (luminance(dark) + 0.05);
    for fill in [ACTION, ACTION_HOVER, ACTION_PRESSED] {
        assert!(contrast(fill, ON_ACTION) >= 4.5, "{fill}");
    }
    assert!(contrast(NAV_INK, NAV_SELECTED) >= 4.5);
    assert!(contrast(NAV_MARK, NAV_SELECTED) >= 3.0);
    for background in [
        BACKGROUND,
        WORK_SURFACE,
        SURFACE_RAISED,
        SURFACE_ELEVATED,
        NAV_SELECTED,
    ] {
        assert!(contrast(ACCENT, background) >= 3.0);
    }
}
