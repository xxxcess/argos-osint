use fleetworks_contracts::search::ActorSearchResponse;
use fleetworks_contracts::search::IndexStatus;
use rune::Env;
use rune::Runtime;
use rune::TextEdit;

use crate::app;
use crate::app::Intent;
use crate::app::Load;
use crate::backend::ReadKind;
use crate::brain::Brain;
use crate::connection::ConnectionStatus;
use crate::workspaces::WorkspaceRow;
use crate::Page;
use crate::State;
use fleetworks_contracts::capabilities::Capabilities;
use fleetworks_contracts::connect::RegistrationReceipt;
use fleetworks_contracts::context::Permission;
use fleetworks_contracts::context::RegisteredContext;
use fleetworks_workstation::native::WorkspaceState;

#[test]
fn wide_and_compact_sidebar_headers_show_the_symbol_alone() {
    let env = Env {
        system_dark: true,
        scale: 1.0,
    };
    let mut wide = Runtime::new(State::fixture(), app::view, (1180.0, 800.0), env);
    wide.frame(0.0);
    assert!(
        wide.find("brand-mark").is_some(),
        "the approved symbol, named Fleetworks, heads the sidebar"
    );
    let mut narrow = Runtime::new(State::fixture(), app::view, (640.0, 480.0), env);
    narrow.frame(0.0);
    assert!(narrow.find("compact-icon-rail").is_some());
    assert!(narrow.find("brand-mark").is_some());
}

#[test]
fn one_backdrop_spans_setup_and_the_native_shell() {
    let size = (1180.0, 800.0);
    let mut state = registered_fixture();
    state.startup = crate::startup::Startup::cold_launch();
    let mut runtime = Runtime::new(
        state,
        app::view,
        size,
        Env {
            system_dark: true,
            scale: 1.0,
        },
    );
    let backdrop = |runtime: &Runtime<State>| {
        let mut elements = runtime
            .elements()
            .into_iter()
            .filter(|element| element.key.as_deref() == Some("space-backdrop-nebula"));
        let nebula = elements.next().expect("window backdrop");
        assert!(elements.next().is_none());
        assert_eq!(nebula.rect, [0.0, 0.0, size.0, size.1]);
        nebula.path
    };

    runtime.frame(0.0);
    assert!(runtime.find("startup").is_some());
    let setup_path = backdrop(&runtime);
    runtime.update(|state, tx| {
        state.startup.finish();
        state.navigate(Page::Brain);
        tx.instant();
    });
    runtime.frame(1.0);
    assert!(runtime.find("app-shell").is_some());
    assert_eq!(backdrop(&runtime), setup_path);
    runtime.update(|state, _| state.navigate(Page::Jobs));
    runtime.frame(1.2);
    runtime.frame(1.7);
    assert_eq!(backdrop(&runtime), setup_path);
    let commits = runtime.stats.commits;
    runtime.frame(2.0);
    runtime.frame(2.5);
    assert_eq!(runtime.stats.commits, commits);
}

#[test]
fn primary_navigation_and_status_controls_stay_anchored_across_destinations() {
    for (assistant, reduced_motion) in [(false, false), (true, false), (true, true)] {
        let mut state = registered_fixture();
        state.assistant.enabled = assistant;
        let mut runtime = Runtime::new(
            state,
            app::view,
            (1600.0, 800.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.set_system_reduced_motion(reduced_motion);
        runtime.frame(0.0);
        runtime.frame(0.1);
        let initial = runtime.elements();
        let anchors: Vec<_> = initial
            .iter()
            .filter(|el| {
                el.key
                    .as_deref()
                    .is_some_and(|key| key.starts_with("top-tab-"))
            })
            .map(|el| (el.key.as_deref().expect("destination key"), el.rect))
            .collect();
        let labels: Vec<_> = initial
            .iter()
            .filter(|element| {
                element
                    .key
                    .as_deref()
                    .is_some_and(|key| key.starts_with("top-tab-"))
            })
            .map(|element| element.label.as_deref().expect("destination label"))
            .collect();
        assert_eq!(labels, ["Data", "Vault", "Roles", "Tools", "Jobs"]);
        let status = runtime
            .presented("workstation-status-controls")
            .expect("workstation status controls");
        assert_eq!(runtime.find("assistant-dock").is_some(), assistant);
        runtime.update(|_, tx| tx.focus("top-tab-brain", true));
        runtime.frame(0.2);
        runtime.key(rune::KeyEvent {
            key: rune::Key::Tab,
            mods: rune::Mods::default(),
        });
        runtime.frame(0.3);
        assert!(status_check_element(&runtime, "top-tab-vault").focused);
        for page in [
            Page::Brain,
            Page::Vault,
            Page::Models,
            Page::Tools,
            Page::Brain,
            Page::Jobs,
        ] {
            let key = format!("top-tab-{}", page.key());
            runtime.update(|_, tx| tx.focus(key.clone(), true));
            runtime.frame(1.0 / 60.0);
            runtime.key(rune::KeyEvent {
                key: rune::Key::Enter,
                mods: rune::Mods::default(),
            });
            runtime.frame(0.0);
            assert_eq!(runtime.state.page, page, "{key} activates by keyboard");
            let screen = format!("screen-{}", page.key());
            let incoming = status_check_element(&runtime, &screen);
            assert_eq!(incoming.rect, incoming.target, "layout lands immediately");
            if reduced_motion {
                assert_eq!(incoming.opacity, 1.0);
            } else {
                assert!(
                    (0.87..1.0).contains(&incoming.opacity),
                    "motion-enabled destination enters visibly: {incoming:?}"
                );
            }
            if page == Page::Jobs {
                let list = status_check_element(&runtime, "jobs-list-view");
                assert_eq!(
                    list.rect, list.target,
                    "Jobs enters with its layout in place"
                );
                assert_eq!(list.opacity, incoming.opacity, "Jobs uses the pane fade");
            }
            assert!(
                runtime.elements().iter().all(|el| {
                    !el.exiting
                        || !el
                            .key
                            .as_deref()
                            .is_some_and(|key| key.starts_with("screen-"))
                }),
                "the previous destination must leave on the input frame"
            );
            let selected = status_check_element(&runtime, &key);
            assert_eq!(selected.role, "button");
            assert!(selected.focused && selected.item_selected, "{selected:?}");
            assert!(runtime.find("context-rail").is_none());
            for (key, rect) in &anchors {
                assert_eq!(
                    runtime.presented(key).map(|(bounds, _)| bounds),
                    Some(*rect),
                    "{key} moved on {page:?}"
                );
            }
            assert_eq!(
                runtime.presented("workstation-status-controls"),
                Some(status)
            );
            for _ in 0..7 {
                runtime.frame(1.0 / 60.0);
            }
            let settled = status_check_element(&runtime, &screen);
            assert!(
                settled.opacity >= 0.999,
                "the entrance is brief: {settled:?}"
            );
            assert_eq!(settled.rect, incoming.rect, "only opacity changes");
            if page == Page::Jobs {
                runtime.update(|state, _| state.open_job("synthetic-job"));
                runtime.frame(0.0);
                let logs = status_check_element(&runtime, "jobs-detail-view");
                assert_eq!(
                    logs.rect == logs.target,
                    reduced_motion,
                    "a log opens within Jobs: {logs:?}"
                );
                for _ in 0..16 {
                    runtime.frame(1.0 / 60.0);
                }
                let (x, y) = runtime.find("jobs-back-to-list").expect("Back to jobs");
                runtime.pointer_down(x, y);
                runtime.pointer_up(x, y);
                runtime.frame(0.0);
                let list = status_check_element(&runtime, "jobs-list-view");
                assert_eq!(
                    list.rect == list.target,
                    reduced_motion,
                    "Back returns to the list within Jobs: {list:?}"
                );
            }
        }
        let (x, y) = runtime.find("nav-workstation").expect("Home avatar");
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(0.0);
        assert_eq!(runtime.state.page, Page::Workstation);
        assert!(runtime.find("screen-workstation").is_some());
    }
}

#[test]
fn host_metrics_and_inbox_share_the_wide_tabs_row_without_overlap() {
    use crate::workstation_dashboard::HostMetrics;

    for (width, in_navigation, values_shown) in [
        (640.0, false, true),
        (859.0, false, true),
        (860.0, true, false),
        (1010.0, true, true),
        (1180.0, true, true),
        (1440.0, true, true),
    ] {
        let mut state = registered_fixture();
        state.seed_inbox_drawer_fixture();
        state.inbox.open = false;
        state.apply_host_metrics(Ok(HostMetrics {
            cpu_percent: Some(100.0),
            memory_percent: Some(88.0),
            disk_percent: Some(96.0),
            ..HostMetrics::default()
        }));
        let mut runtime = Runtime::new(
            state,
            app::view,
            (width, 800.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.set_system_reduced_motion(true);
        runtime.frame(0.0);
        runtime.frame(0.1);

        let metrics = status_check_element(&runtime, "toolbar-telemetry");
        let bell = status_check_element(&runtime, "inbox-toggle");
        let folder =
            assert_status_check_fully_visible(&runtime, crate::views::WORKSTATION_FOLDER_TOGGLE);
        assert_eq!(metrics.rect, metrics.visible, "metrics at {width}");
        assert_eq!(bell.rect, bell.visible, "bell at {width}");
        assert!(bell
            .label
            .as_deref()
            .is_some_and(|label| label.contains("unread")));
        assert_eq!(
            metrics.label.as_deref(),
            Some("Gateway telemetry, CPU 100%, memory 88%, disk 96%")
        );
        for key in ["CPU", "MEM", "DSK"] {
            let badge = status_check_element(&runtime, key);
            assert_eq!(badge.rect, badge.visible, "resource {key} at {width}");
            assert_eq!(
                runtime.find(&format!("{key}-value")).is_some(),
                values_shown
            );
        }
        let owner = if in_navigation {
            "route-tabs-bar"
        } else {
            "toolbar"
        };
        assert!(metrics.path.split('/').any(|part| part == owner));
        assert!(bell.path.split('/').any(|part| part == owner));
        assert!(folder.path.contains("/workstation-folder-controls/"));
        let center = |rect: [f32; 4], axis| rect[axis] + rect[axis + 2] / 2.0;
        assert!((center(metrics.rect, 1) - center(bell.rect, 1)).abs() < 0.5);
        assert!(metrics.rect[0] + metrics.rect[2] <= bell.rect[0] + 0.5);
        if in_navigation {
            let tabs = status_check_element(&runtime, "floating-route-tabs").rect;
            let band = status_check_element(&runtime, "route-tabs-bar").rect;
            assert!(
                (tabs[0] - band[0] - 20.0).abs() < 0.5,
                "tabs left-aligned at {width}"
            );
            assert!(
                (center(tabs, 1) - center(bell.rect, 1)).abs() < 0.5,
                "controls on the tab row at {width}"
            );
            assert!(
                tabs[0] + tabs[2] + 6.0 <= metrics.rect[0],
                "tabs and metrics fit at {width}"
            );
            let activity = status_check_element(&runtime, "activity-slot").rect;
            assert!(tabs[0] + tabs[2] <= activity[0]);
            assert!(activity[0] + activity[2] <= metrics.rect[0]);
            assert!(!runtime
                .elements()
                .iter()
                .any(|element| element.text.as_deref() == Some("Online")));
        }
    }
}

#[test]
fn moving_the_inbox_bell_to_the_navigation_row_keeps_keyboard_focus() {
    let mut runtime = Runtime::new(
        registered_fixture(),
        app::view,
        (859.0, 800.0),
        Env {
            system_dark: true,
            scale: 1.0,
        },
    );
    runtime.set_system_reduced_motion(true);
    runtime.frame(0.0);
    runtime.frame(0.1);
    runtime.update(|_, tx| tx.focus("inbox-toggle", true));
    runtime.frame(0.2);
    assert!(status_check_element(&runtime, "inbox-toggle").focused);
    for (step, width) in [860.0, 859.0].into_iter().enumerate() {
        runtime.set_viewport((width, 800.0), 1.0);
        let now = 1.0 + step as f64;
        runtime.frame(now);
        runtime.frame(now + 0.2);
        let bell = status_check_element(&runtime, "inbox-toggle");
        assert!(
            bell.focused && bell.focus_visible,
            "Inbox focus at {width}: {bell:?}"
        );
    }
}

#[test]
fn collapsed_sidebar_keeps_destination_focus_when_the_navigation_surface_changes() {
    const TOGGLE: &str = "sidebar-toggle";
    const RAIL: &str = "compact-icon-rail";
    const JOBS: &str = "nav-jobs";
    const TOP_JOBS: &str = "top-tab-jobs";
    const HOME: &str = "nav-workstation";
    let has_current_destination_description = |runtime: &Runtime<State>, key: &str| {
        runtime.accessibility_tree().nodes.iter().any(|(_, node)| {
            node.author_id() == Some(key)
                && node
                    .description()
                    .is_some_and(|description| description.ends_with("Current destination"))
        })
    };
    let mut runtime = Runtime::new(
        registered_fixture(),
        app::view,
        (840.0, 800.0),
        Env::new(true, 1.0),
    );
    runtime.on_key = app::spec().on_key;
    runtime.set_system_reduced_motion(true);
    runtime.frame(0.0);
    runtime.frame(0.02);
    assert!(runtime.find(RAIL).is_none());
    assert!(runtime.find("floating-route-tabs").is_none());
    assert_eq!(
        status_check_element(&runtime, TOGGLE).label.as_deref(),
        Some("Hide sidebar")
    );

    let press = |runtime: &mut Runtime<State>, key| {
        runtime.key(rune::KeyEvent {
            key,
            mods: rune::Mods::default(),
        });
        runtime.frame(0.02);
    };
    runtime.update(|_, tx| tx.focus(TOGGLE, true));
    runtime.frame(0.02);
    press(&mut runtime, rune::Key::Text(" ".into()));
    assert!(!runtime.state.sidebar.is_open());
    assert_eq!(
        status_check_element(&runtime, TOGGLE).label.as_deref(),
        Some("Show sidebar")
    );
    assert!(runtime.find(RAIL).is_some());
    assert!(runtime.find("floating-route-tabs").is_none());
    let jobs = status_check_element(&runtime, JOBS);
    assert_eq!(jobs.label.as_deref(), Some("Jobs"));
    assert!(jobs.focusable);
    assert_eq!(jobs.visible, jobs.rect);
    assert!(jobs.path.split('/').any(|part| part == RAIL));
    assert!(has_current_destination_description(&runtime, HOME));
    assert!(!has_current_destination_description(&runtime, JOBS));

    let focusable = runtime
        .elements()
        .iter()
        .filter(|element| element.focusable && !element.exiting && !element.inert)
        .count();
    for _ in 0..focusable {
        if status_check_element(&runtime, JOBS).focused {
            break;
        }
        press(&mut runtime, rune::Key::Tab);
    }
    let jobs = status_check_element(&runtime, JOBS);
    assert!(jobs.focused && jobs.focus_visible);
    press(&mut runtime, rune::Key::Text(" ".into()));
    assert_eq!(runtime.state.page, Page::Jobs);
    assert!(has_current_destination_description(&runtime, JOBS));
    assert!(!has_current_destination_description(&runtime, HOME));

    let resize = |runtime: &mut Runtime<State>, width, now| {
        runtime.set_viewport((width, 800.0), 1.0);
        runtime.frame(now);
        runtime.frame(now + 0.02);
    };
    for (width, now, target) in [(900.0, 1.0, TOP_JOBS), (840.0, 2.0, JOBS)] {
        resize(&mut runtime, width, now);
        assert_eq!(runtime.find(RAIL).is_some(), target == JOBS);
        assert_eq!(
            runtime.find("floating-route-tabs").is_some(),
            target == TOP_JOBS
        );
        let destination = status_check_element(&runtime, target);
        assert_eq!(destination.rect, destination.visible, "{destination:?}");
        assert!(
            destination.focused && destination.focus_visible,
            "{destination:?}"
        );
        assert_eq!(runtime.state.page, Page::Jobs);
        assert!(has_current_destination_description(&runtime, target));
    }

    runtime.update(|state, tx| {
        state.navigate(Page::Brain);
        tx.focus(crate::data_catalog::FILTER, true);
    });
    runtime.frame(3.0);
    let search_focus = |runtime: &Runtime<State>| {
        runtime.elements().into_iter().any(|element| {
            element.focused
                && element.focus_visible
                && element.path.ends_with(crate::data_catalog::FILTER_INPUT)
        })
    };
    assert!(search_focus(&runtime));
    for (width, now) in [(900.0, 4.0), (840.0, 5.0)] {
        resize(&mut runtime, width, now);
        assert!(search_focus(&runtime), "Data search focus at {width}");
    }
}

#[test]
fn resource_scope_is_visible_with_and_without_primary_navigation() {
    for width in [859.0, 860.0] {
        let mut state = registered_fixture();
        state.registration.context = None;
        state.page = Page::Tools;
        let mut runtime = Runtime::new(
            state,
            app::view,
            (width, 800.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.set_system_reduced_motion(true);
        runtime.frame(0.0);
        runtime.frame(0.1);
        assert_eq!(
            runtime.find("floating-route-tabs").is_some(),
            width >= 860.0
        );
        let scope = status_check_element(&runtime, "resource-scope");
        assert_eq!(scope.text.as_deref(), Some("Backend-wide"));
        assert_eq!(scope.rect, scope.visible);
        for page in [Page::Brain, Page::Vault, Page::Models] {
            runtime.update(|state, _| state.navigate(page));
            runtime.frame(0.15);
            assert!(
                runtime.find("resource-scope").is_none(),
                "{page:?} at {width}"
            );
        }
        runtime.update(|state, _| state.navigate(Page::Jobs));
        runtime.frame(0.2);
        let scope = status_check_element(&runtime, "resource-scope");
        assert_eq!(
            scope.text.as_deref(),
            Some("Workstation activity: registration required")
        );
        assert_eq!(scope.rect, scope.visible);
    }
}

#[test]
fn workstation_controls_keep_keyboard_focus_when_the_workspace_narrows() {
    const WORKSTATION: &str = crate::views::WORKSTATION_FOLDER_TOGGLE;
    const CONNECT: &str = crate::views::WORKSTATION_CONNECTION_TOGGLE;
    const OPTIONS: &str = "workstation-folder-options";
    const CHEVRON: &str = "workstation-folder-chevron";
    const CHOOSE: &str = "workstation-folder-choose";
    const ADD_FOLDER: &str = "startup-add-folder";
    let mut runtime = Runtime::new(
        registered_fixture(),
        app::view,
        (1440.0, 860.0),
        Env {
            system_dark: true,
            scale: 1.0,
        },
    );
    runtime.on_key = app::spec().on_key;
    runtime.set_system_reduced_motion(true);
    runtime.frame(0.0);
    runtime.frame(0.1);
    runtime.update(|_, tx| tx.focus(WORKSTATION, true));
    runtime.frame(0.2);
    let wide = assert_status_check_fully_visible(&runtime, WORKSTATION);
    assert!(wide.focused);
    assert!(wide.path.contains("/workstation-folder-controls/"));
    runtime.set_viewport((640.0, 480.0), 1.0);
    runtime.frame(0.3);
    runtime.frame(0.4);
    let compact = assert_status_check_fully_visible(&runtime, WORKSTATION);
    assert!(compact.path.contains("/workstation-folder-controls/"));
    assert!(
        compact.focus_visible,
        "the Workstation control keeps keyboard focus"
    );
    let mut frame = 24;
    assert!(runtime.find(OPTIONS).is_none());
    let connect = assert_status_check_fully_visible(&runtime, CONNECT);
    assert_eq!(connect.expanded, Some(false));
    assert_eq!(connect.rect[1], compact.rect[1]);
    assert!(connect.rect[0] > compact.rect[0] + compact.rect[2]);
    press_status_check(&mut runtime, &mut frame);
    let options = assert_status_check_fully_visible(&runtime, OPTIONS);
    assert!(options.rect[0] > compact.rect[0] + compact.rect[2]);
    let chevron = assert_status_check_fully_visible(&runtime, CHEVRON);
    let choose = assert_status_check_fully_visible(&runtime, CHOOSE);
    assert!(choose.path.starts_with(&options.path));
    assert_eq!(choose.role, "button");
    assert_eq!(choose.help, choose.label);
    assert_eq!((choose.rect[2], choose.rect[3]), (44.0, 44.0));
    assert_eq!(choose.rect[1], compact.rect[1]);
    assert!(choose.focus_visible);
    assert_eq!(choose.label.as_deref(), Some("Choose folder"));
    assert!(chevron.path.starts_with(&options.path));
    assert!(!chevron.focusable);
    assert!(compact.rect[0] + compact.rect[2] <= chevron.rect[0]);
    assert!(chevron.rect[0] + chevron.rect[2] <= choose.rect[0]);
    assert_eq!(status_check_element(&runtime, CONNECT).rect, connect.rect);
    assert!(!runtime.accessibility_json().to_string().contains(CHEVRON));
    assert!(runtime.find("workstation-folder-add").is_none());
    let expanded = status_check_element(&runtime, WORKSTATION);
    assert_eq!(expanded.rect, compact.rect);
    assert_eq!(expanded.expanded, Some(true));

    let escape = || rune::KeyEvent {
        key: rune::Key::Escape,
        mods: rune::Mods::default(),
    };
    runtime.key(escape());
    tick_status_checks(&mut runtime, &mut frame);
    assert!(runtime.find(OPTIONS).is_none());
    assert!(status_check_element(&runtime, WORKSTATION).focus_visible);

    press_status_check(&mut runtime, &mut frame);
    focus_status_check(&mut runtime, WORKSTATION, &mut frame);
    press_status_check(&mut runtime, &mut frame);
    assert!(runtime.find(OPTIONS).is_none());
    assert!(status_check_element(&runtime, WORKSTATION).focus_visible);

    press_status_check(&mut runtime, &mut frame);
    focus_status_check(&mut runtime, CHOOSE, &mut frame);
    press_status_check(&mut runtime, &mut frame);
    assert!(runtime.state.startup.active());
    assert!(runtime.find("startup-folder-grid").is_some());
    focus_status_check(&mut runtime, ADD_FOLDER, &mut frame);
    press_status_check(&mut runtime, &mut frame);
    assert!(runtime.find("startup-folder-path").is_some());
    runtime.key(escape());
    tick_status_checks(&mut runtime, &mut frame);
    assert!(runtime.find("startup-folder-grid").is_some());
    runtime.key(escape());
    tick_status_checks(&mut runtime, &mut frame);
    assert!(status_check_element(&runtime, WORKSTATION).focus_visible);
}

#[test]
fn workstation_controls_stay_fixed_as_status_checks_scroll_under_them() {
    use fleetworks_contracts::readiness::ReadinessAction;
    use fleetworks_contracts::readiness::ReadinessActionId;
    use fleetworks_contracts::readiness::ReadinessCheck;
    use fleetworks_contracts::readiness::ReadinessCheckId;
    use fleetworks_contracts::readiness::ReadinessState;
    use fleetworks_contracts::readiness::WorkstationReadiness;

    const STRIP: &str = "workstation-control-strip";
    const ACTIONS: &str = "workstation-status-actions";
    const CONNECTION: &str = crate::views::WORKSTATION_CONNECTION_TOGGLE;
    const OPTIONS: &str = "workstation-connection-options";
    const FOLDER: &str = crate::views::WORKSTATION_FOLDER_TOGGLE;
    const FOLDER_GROUP: &str = "workstation-folder-controls";
    const FOLDER_OPTIONS: &str = "workstation-folder-options";
    const CHOOSE: &str = "workstation-folder-choose";
    const CLOUD: &str = crate::views::CONNECT_DISTRIBUTED;
    const POWER: &str = "workstation-connection-embedded";
    const SEED: &str = "workstation-connection-seed";
    const OBSERVED: &str = "2026-01-01T00:00:00Z";
    for (size, needs_seed) in [((640.0, 480.0), true), ((1440.0, 860.0), false)] {
        let mut state = registered_fixture();
        let mut checks = vec![ReadinessCheck::new(
            ReadinessCheckId::Jobs,
            ReadinessState::Ready,
            "synthetic_check".into(),
            "Checked the current jobs read. ".repeat(300),
            OBSERVED.into(),
        )];
        checks.push(ReadinessCheck::new(
            ReadinessCheckId::Gateway,
            ReadinessState::Ready,
            "synthetic_check".into(),
            "The registered gateway is ready.".into(),
            OBSERVED.into(),
        ));
        if needs_seed {
            state.backend.profile = Load::Ready(crate::backend::ProfileSnapshot {
                configuration_revision: 1,
                configuration_format: 4,
                accounts: Vec::new(),
                tool_credentials: Vec::new(),
                setup_required: false,
                portable_schema_version: 4,
            });
            let mut catalog = ReadinessCheck::new(
                ReadinessCheckId::ActorCatalog,
                ReadinessState::NotReady,
                "database_catalog_empty".into(),
                "The catalog is empty at the current checkpoint.".into(),
                OBSERVED.into(),
            );
            catalog.fresh_for_ms = 60_000;
            catalog.actions.push(ReadinessAction::new(
                ReadinessActionId::SeedActors,
                Permission::MaintainBackend,
                true,
            ));
            checks.push(catalog);
        }
        let mut readiness =
            WorkstationReadiness::new("synthetic-deployment".into(), OBSERVED.into(), checks);
        readiness.registration = Some(RegistrationReceipt::new(
            "synthetic-deployment".into(),
            "synthetic-node".into(),
            "synthetic-registration".into(),
            None,
            1,
        ));
        state.complete_readiness(Ok(readiness));
        state.expanded_readiness.insert(ReadinessCheckId::Jobs);
        let mut runtime = Runtime::new(state, app::view, size, Env::new(true, 1.0));
        runtime.on_key = app::spec().on_key;
        runtime.set_system_reduced_motion(true);
        runtime.frame(0.0);
        runtime.frame(0.1);
        let health = status_check_element(&runtime, "workstation-health-card");
        let active = status_check_element(&runtime, "workstation-active-work");
        let activity = status_check_element(&runtime, "workstation-activity");
        let viewport = status_check_element(&runtime, "workstation-body");
        let top_gap = health.rect[1] - viewport.rect[1];
        assert!(
            (top_gap - 12.0).abs() <= 0.5,
            "Health top gap at {size:?}: {top_gap}"
        );
        assert_eq!(health.rect[0], active.rect[0]);
        assert!(active.rect[1] >= health.rect[1] + health.rect[3]);
        let gateway = status_check_element(&runtime, "readiness-gateway");
        let jobs = status_check_element(&runtime, "readiness-jobs");
        if size.0 > 1_000.0 {
            assert_eq!(active.rect[1], activity.rect[1]);
            assert!(active.rect[0] + active.rect[2] <= activity.rect[0]);
            assert!((319.5..=440.5).contains(&active.rect[2]));
            assert!(activity.rect[2] > active.rect[2]);
            assert!(
                (health.rect[0] + health.rect[2] - activity.rect[0] - activity.rect[2]).abs()
                    <= 0.5
            );
            assert_ne!(gateway.target[0], jobs.target[0]);
            assert_eq!(gateway.target[1], jobs.target[1]);
        } else {
            assert_eq!(active.rect[0], activity.rect[0]);
            assert_eq!(health.rect[2], active.rect[2]);
            assert_eq!(active.rect[2], activity.rect[2]);
            assert!(activity.rect[1] >= active.rect[1] + active.rect[3]);
            assert_eq!(gateway.target[0], jobs.target[0]);
            assert_ne!(gateway.target[1], jobs.target[1]);
        }
        let strip = assert_status_check_fully_visible(&runtime, STRIP);
        let controls = assert_status_check_fully_visible(&runtime, ACTIONS);
        let folder_group = assert_status_check_fully_visible(&runtime, FOLDER_GROUP);
        let folder = assert_status_check_fully_visible(&runtime, FOLDER);
        let avatar = assert_status_check_fully_visible(&runtime, CONNECTION);
        assert!(controls.path.starts_with(&strip.path));
        assert!(folder_group.path.starts_with(&controls.path));
        assert!(folder.path.starts_with(&folder_group.path));
        assert!(!avatar.path.starts_with(&folder_group.path));
        assert_eq!((folder.rect[2], folder.rect[3]), (44.0, 44.0));
        assert_eq!((avatar.rect[2], avatar.rect[3]), (44.0, 44.0));
        assert_eq!(folder.role, "button");
        assert_eq!(avatar.role, "button");
        assert_eq!(folder.expanded, Some(false));
        assert_eq!(avatar.expanded, Some(false));
        assert!(runtime.find(FOLDER_OPTIONS).is_none());
        assert!(runtime.find(OPTIONS).is_none());
        let [left, top, width, height] = status_check_element(&runtime, "page-content").rect;
        let left_gap = folder.rect[0] - left;
        let bottom_gap = top + height - folder.rect[1] - folder.rect[3];
        let right_gap = left + width - avatar.rect[0] - avatar.rect[2];
        assert!((0.0..=36.0).contains(&left_gap));
        assert!((0.0..=36.0).contains(&bottom_gap));
        assert_eq!(right_gap, left_gap);
        assert_eq!(avatar.rect[1], folder.rect[1]);
        assert_eq!(controls.fill.a, 0.0);
        runtime.update(|_, tx| tx.scroll_to_bottom_instant("workstation-body"));
        runtime.frame(0.2);
        let table = status_check_element(&runtime, "readiness-status-table");
        let activity = status_check_element(&runtime, "workstation-activity");
        assert!(table.scrolled[1] > 1.0);
        assert!(table.rect[1] + table.rect[3] <= controls.rect[1] + 0.5);
        assert!(activity.rect[1] + activity.rect[3] <= controls.rect[1] + 0.5);
        assert_eq!(status_check_element(&runtime, ACTIONS).rect, controls.rect);
        assert_eq!(status_check_element(&runtime, FOLDER).rect, folder.rect);
        assert_eq!(status_check_element(&runtime, CONNECTION).rect, avatar.rect);

        let mut frame = 12;
        focus_status_check(&mut runtime, FOLDER, &mut frame);
        press_status_check(&mut runtime, &mut frame);
        let folder_options = assert_status_check_fully_visible(&runtime, FOLDER_OPTIONS);
        let expanded_controls = assert_status_check_fully_visible(&runtime, ACTIONS);
        assert_eq!(expanded_controls.fill.a, 0.0);
        assert_eq!(folder_options.fill.a, 0.0);
        assert!(status_check_element(&runtime, CHOOSE).focus_visible);
        assert_eq!(status_check_element(&runtime, CONNECTION).rect, avatar.rect);
        assert_eq!(status_check_element(&runtime, FOLDER).rect, folder.rect);
        assert!(runtime.find(OPTIONS).is_none());

        focus_status_check(&mut runtime, CONNECTION, &mut frame);
        press_status_check(&mut runtime, &mut frame);
        let options = assert_status_check_fully_visible(&runtime, OPTIONS);
        assert_eq!(options.fill.a, 0.0);
        assert!(options.rect[1] + options.rect[3] <= avatar.rect[1] + 0.5);
        let expanded_avatar = status_check_element(&runtime, CONNECTION);
        assert_eq!(expanded_avatar.rect, avatar.rect);
        assert_eq!(expanded_avatar.expanded, Some(true));
        assert_eq!(status_check_element(&runtime, FOLDER).rect, folder.rect);
        assert!(runtime.find(FOLDER_OPTIONS).is_none());
        assert_eq!(status_check_element(&runtime, FOLDER).expanded, Some(false));
        let cloud = assert_status_check_fully_visible(&runtime, CLOUD);
        let power = assert_status_check_fully_visible(&runtime, POWER);
        for action in [&cloud, &power] {
            assert_eq!((action.rect[2], action.rect[3]), (44.0, 44.0));
            assert_eq!(action.rect[0], avatar.rect[0]);
            assert_eq!(action.role, "button");
            assert!(action.focusable);
        }
        let connect_label = Some("Connect to a Distributed backend");
        assert_eq!(cloud.label.as_deref(), connect_label);
        assert_eq!(cloud.help.as_deref(), connect_label);
        assert!(cloud.focus_visible);
        assert_eq!(power.label.as_deref(), Some("Start Embedded"));
        assert!(cloud.rect[1] + cloud.rect[3] <= power.rect[1]);
        assert!(power.rect[1] + power.rect[3] <= avatar.rect[1]);
        if needs_seed {
            let seed = assert_status_check_fully_visible(&runtime, SEED);
            assert_eq!(seed.label.as_deref(), Some("Seed actors"));
            assert!(seed.focusable);
            assert!(cloud.rect[1] + cloud.rect[3] <= seed.rect[1]);
            assert!(seed.rect[1] + seed.rect[3] <= power.rect[1]);
        } else {
            assert!(runtime.find(SEED).is_none());
        }
        assert_eq!(
            status_check_element(&runtime, "readiness-status-table").scrolled,
            table.scrolled
        );

        let escape = || rune::KeyEvent {
            key: rune::Key::Escape,
            mods: rune::Mods::default(),
        };
        runtime.key(escape());
        tick_status_checks(&mut runtime, &mut frame);
        assert!(runtime.find(OPTIONS).is_none());
        assert!(runtime.find(FOLDER_OPTIONS).is_none());
        let collapsed_avatar = status_check_element(&runtime, CONNECTION);
        assert_eq!(collapsed_avatar.rect, avatar.rect);
        assert_eq!(collapsed_avatar.expanded, Some(false));
        assert!(collapsed_avatar.focus_visible);

        press_status_check(&mut runtime, &mut frame);
        focus_status_check(&mut runtime, FOLDER, &mut frame);
        press_status_check(&mut runtime, &mut frame);
        assert!(runtime.find(OPTIONS).is_none());
        assert!(status_check_element(&runtime, CHOOSE).focus_visible);
        runtime.key(escape());
        tick_status_checks(&mut runtime, &mut frame);
        assert!(runtime.find(FOLDER_OPTIONS).is_none());
        assert_eq!(status_check_element(&runtime, CONNECTION).rect, avatar.rect);
        let collapsed_folder = status_check_element(&runtime, FOLDER);
        assert_eq!(collapsed_folder.rect, folder.rect);
        assert_eq!(collapsed_folder.expanded, Some(false));
        assert!(collapsed_folder.focus_visible);
        assert_eq!(status_check_element(&runtime, ACTIONS).rect, controls.rect);
        assert_eq!(
            status_check_element(&runtime, "readiness-status-table").scrolled,
            table.scrolled
        );
    }
}

#[test]
fn connect_power_requires_confirmation_before_stopping_embedded() {
    use fleetworks_contracts::readiness::ReadinessCheck;
    use fleetworks_contracts::readiness::ReadinessCheckId;
    use fleetworks_contracts::readiness::ReadinessState;
    use fleetworks_contracts::readiness::WorkstationReadiness;
    use fleetworks_workstation::native::BackendKind;

    const WORKSTATION: &str = crate::views::WORKSTATION_FOLDER_TOGGLE;
    const CONNECT: &str = crate::views::WORKSTATION_CONNECTION_TOGGLE;
    const CLOUD: &str = crate::views::CONNECT_DISTRIBUTED;
    const POWER: &str = crate::views::CONNECT_EMBEDDED;
    const CHOOSE: &str = "workstation-folder-choose";
    const FOLDER_CHEVRON: &str = "workstation-folder-chevron";
    const WORKSTATION_CONNECT_CHEVRON: &str = "workstation-connect-chevron";
    const CONNECTION_CHEVRON: &str = "workstation-connection-chevron";
    const FOLDER_OPTIONS: &str = "workstation-folder-options";
    const CONNECTION_OPTIONS: &str = "workstation-connection-options";
    const SEED: &str = "workstation-connection-seed";
    const DIALOG: &str = "stop-embedded-dialog";
    const CANCEL: &str = "stop-embedded-cancel";
    const CONFIRM: &str = "stop-embedded-confirm";
    const OBSERVED: &str = "2026-01-01T00:00:00Z";
    let mut state = registered_fixture();
    state.backend_kind = BackendKind::Local;
    let epoch = state.connection.epoch;
    let registration = state.registration.context.clone();
    let mut catalog = ReadinessCheck::new(
        ReadinessCheckId::ActorCatalog,
        ReadinessState::NotReady,
        "database_catalog_empty".into(),
        "The catalog is empty at the current checkpoint.".into(),
        OBSERVED.into(),
    );
    catalog.fresh_for_ms = 60_000;
    let mut readiness = WorkstationReadiness::new(
        "synthetic-deployment".into(),
        OBSERVED.into(),
        vec![catalog],
    );
    readiness.registration = Some(RegistrationReceipt::new(
        "synthetic-deployment".into(),
        "synthetic-node".into(),
        "synthetic-registration".into(),
        None,
        1,
    ));
    state.complete_readiness(Ok(readiness));
    let mut runtime = Runtime::new(state, app::view, (640.0, 480.0), Env::new(true, 1.0));
    runtime.on_key = app::spec().on_key;
    runtime.set_system_reduced_motion(true);
    runtime.frame(0.0);

    let assert_running = |runtime: &Runtime<State>| {
        assert!(runtime.state.connected());
        assert!(runtime.find("inbox-toggle").is_some());
        assert_eq!(runtime.state.connection.epoch, epoch);
        assert_eq!(runtime.state.registration.context, registration);
        assert!(!runtime.state.local_backend.stopping);
        assert!(!runtime.state.intents.contains(&Intent::StopLocalBackend));
    };
    let assert_confirmation = |runtime: &Runtime<State>| {
        assert_running(runtime);
        assert_eq!(
            assert_status_check_fully_visible(runtime, DIALOG).role,
            "dialog"
        );
        let cancel = assert_status_check_fully_visible(runtime, CANCEL);
        let confirm = assert_status_check_fully_visible(runtime, CONFIRM);
        assert_eq!(cancel.label.as_deref(), Some("Cancel"));
        assert!(cancel.focused);
        assert_eq!(confirm.label.as_deref(), Some("Stop Embedded"));
        assert!(runtime.elements().iter().any(|element| {
            !element.exiting
                && element.path.starts_with(&confirm.path)
                && element.text.as_deref() == Some("Stop Embedded")
                && element.text_color == Some(crate::theme::StatusTone::Err.fg())
        }));
    };

    let mut frame = 0;
    focus_status_check(&mut runtime, WORKSTATION, &mut frame);
    let workstation = assert_status_check_fully_visible(&runtime, WORKSTATION);
    let connect = assert_status_check_fully_visible(&runtime, CONNECT);
    assert!(runtime.find(FOLDER_OPTIONS).is_none());
    assert!(runtime.find(CONNECTION_OPTIONS).is_none());
    assert!(runtime.find(WORKSTATION_CONNECT_CHEVRON).is_none());
    assert_eq!(connect.rect[1], workstation.rect[1]);
    assert!(workstation.rect[0] + workstation.rect[2] <= connect.rect[0]);

    press_status_check(&mut runtime, &mut frame);
    let cloud = assert_status_check_fully_visible(&runtime, CLOUD);
    let choose = assert_status_check_fully_visible(&runtime, CHOOSE);
    let seed = assert_status_check_fully_visible(&runtime, SEED);
    let folder_chevron = assert_status_check_fully_visible(&runtime, FOLDER_CHEVRON);
    let center_x = |rect: [f32; 4]| rect[0] + rect[2] / 2.0;
    assert!(choose.focus_visible);
    assert!(runtime.find(WORKSTATION_CONNECT_CHEVRON).is_none());
    for action in [&cloud, &choose, &seed, &folder_chevron] {
        assert_eq!(center_x(action.rect), center_x(workstation.rect));
    }
    assert!(cloud.rect[1] + cloud.rect[3] <= choose.rect[1]);
    assert!(choose.rect[1] + choose.rect[3] <= seed.rect[1]);
    assert!(seed.rect[1] + seed.rect[3] <= folder_chevron.rect[1]);
    assert!(folder_chevron.rect[1] + folder_chevron.rect[3] <= workstation.rect[1]);
    assert!(!folder_chevron.focusable);
    assert!(runtime.find(CONNECTION_OPTIONS).is_none());

    focus_status_check(&mut runtime, CONNECT, &mut frame);
    press_status_check(&mut runtime, &mut frame);
    let connection_chevron = assert_status_check_fully_visible(&runtime, CONNECTION_CHEVRON);
    let power = assert_status_check_fully_visible(&runtime, POWER);
    assert_eq!(power.label.as_deref(), Some("Stop Embedded"));
    assert!(power.focus_visible);
    assert!(power.rect[1] + power.rect[3] <= connection_chevron.rect[1]);
    assert!(connection_chevron.rect[1] + connection_chevron.rect[3] <= connect.rect[1]);
    for action in [&connection_chevron, &power] {
        assert_eq!(center_x(action.rect), center_x(connect.rect));
    }
    assert!(!connection_chevron.focusable);
    let tree = runtime.accessibility_json().to_string();
    assert!(!tree.contains(CONNECTION_CHEVRON));
    assert_eq!(
        status_check_element(&runtime, WORKSTATION).rect,
        workstation.rect
    );
    assert!(runtime.find(FOLDER_OPTIONS).is_none());
    assert!(runtime.find(CLOUD).is_none());
    assert!(runtime.find(CHOOSE).is_none());
    assert!(runtime.find(SEED).is_none());
    let [x, y, width, height] = power.rect;
    let (x, y) = (x + width / 2.0, y + height / 2.0);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    tick_status_checks(&mut runtime, &mut frame);
    assert_confirmation(&runtime);

    press_status_check(&mut runtime, &mut frame);
    assert!(runtime.find(DIALOG).is_none());
    assert_running(&runtime);
    assert!(status_check_element(&runtime, POWER).focused);

    press_status_check(&mut runtime, &mut frame);
    assert_confirmation(&runtime);
    runtime.key(rune::KeyEvent {
        key: rune::Key::Escape,
        mods: rune::Mods::default(),
    });
    tick_status_checks(&mut runtime, &mut frame);
    assert!(runtime.find(DIALOG).is_none());
    assert_running(&runtime);
    assert!(status_check_element(&runtime, POWER).focused);

    press_status_check(&mut runtime, &mut frame);
    assert_confirmation(&runtime);
    focus_status_check(&mut runtime, CONFIRM, &mut frame);
    press_status_check(&mut runtime, &mut frame);
    assert!(runtime.find(DIALOG).is_none());
    assert_eq!(
        runtime
            .state
            .intents
            .iter()
            .filter(|intent| matches!(intent, Intent::StopLocalBackend))
            .count(),
        1
    );
    assert!(!runtime.state.connected());
    assert_ne!(runtime.state.connection.epoch, epoch);
    assert!(runtime.state.registration.context.is_none());
    assert!(!runtime.state.startup.active());
    let stopped_workstation = assert_status_check_fully_visible(&runtime, WORKSTATION);
    let stopped_connect = assert_status_check_fully_visible(&runtime, CONNECT);
    assert_eq!(stopped_workstation.rect, workstation.rect);
    assert_eq!(stopped_connect.rect, connect.rect);
    assert!(stopped_connect.focus_visible);
    assert!(runtime.find(FOLDER_OPTIONS).is_none());
    assert!(runtime.find(CONNECTION_OPTIONS).is_none());
    assert!(runtime.find(CLOUD).is_none());
    assert!(runtime.find(POWER).is_none());
    assert!(runtime.find("inbox-toggle").is_none());

    press_status_check(&mut runtime, &mut frame);
    let start = assert_status_check_fully_visible(&runtime, POWER);
    assert_eq!(start.rect, power.rect);
    assert_eq!(start.label.as_deref(), Some("Start Embedded"));
    assert!(start.focus_visible);
    assert_eq!(
        assert_status_check_fully_visible(&runtime, CONNECTION_CHEVRON).rect,
        connection_chevron.rect
    );
    assert!(runtime.find(CLOUD).is_none());
    assert!(runtime.find("inbox-toggle").is_none());

    runtime.update(|state, _| state.open_command_panel());
    tick_status_checks(&mut runtime, &mut frame);
    assert!(runtime.find("command-panel-dialog").is_some());
    assert!(!runtime
        .accessibility_json()
        .to_string()
        .contains("Open Inbox"));
}

#[test]
fn real_shell_navigation_works_offline_without_boundary_effects() {
    const WORKSTATION: &str = crate::views::WORKSTATION_FOLDER_TOGGLE;
    const CONNECT: &str = crate::views::WORKSTATION_CONNECTION_TOGGLE;
    let default_state = State::default();
    assert_eq!(default_state.page, Page::Workstation);
    assert!(!default_state.setup_gateway);
    assert!(!default_state.connection_profiles.embedded_target_selected);

    let mut disconnected = Runtime::new(
        State::fixture(),
        app::view,
        (1180.0, 780.0),
        Env {
            system_dark: true,
            scale: 1.0,
        },
    );
    disconnected.on_key = app::spec().on_key;
    disconnected.frame(0.0);
    assert_eq!(disconnected.state.page, Page::Workstation);
    assert!(!disconnected.state.setup_gateway);
    assert!(disconnected.find("sidebar-context-footer").is_none());
    assert!(disconnected.find("nav-workstation").is_some());
    assert!(disconnected.find("nav-setup").is_some());
    assert!(disconnected.find(WORKSTATION).is_some());
    assert!(disconnected.find(CONNECT).is_none());
    assert!(disconnected.find("connection-editor").is_none());
    assert!(disconnected.find("host-resources-card").is_none());
    assert!(disconnected.find("local-client-scope").is_none());
    assert!(disconnected.find("resource-scope").is_none());
    assert!(disconnected.find("deployment").is_none());
    let disconnected_tree = disconnected.accessibility_json().to_string();
    assert!(!disconnected_tree.contains("Host Resources"));
    assert!(!disconnected_tree.contains("Workstation activity: registration required"));
    assert!(!disconnected_tree.contains("6 checks"));
    for page in Page::ALL {
        assert!(
            disconnected.find(&format!("nav-{}", page.key())).is_none(),
            "deployment destination {page:?} stays hidden until gateway is connected"
        );
    }

    let (x, y) = disconnected.find(WORKSTATION).expect("Workstation control");
    let workstation = disconnected
        .presented(WORKSTATION)
        .expect("Workstation control")
        .0;
    disconnected.pointer_down(x, y);
    disconnected.pointer_up(x, y);
    for step in 1..=18 {
        disconnected.frame(f64::from(step) / 60.0);
        assert_eq!(disconnected.presented(WORKSTATION).unwrap().0, workstation);
    }
    let choose = assert_status_check_fully_visible(&disconnected, "workstation-folder-choose");
    assert_eq!(choose.label.as_deref(), Some("Choose folder"));
    assert!(disconnected.find(CONNECT).is_none());

    // Continue with an offline workstation that already has a selected folder.
    disconnected.update(|state, _| {
        state.backend_kind = fleetworks_workstation::native::BackendKind::Local;
        state.connection_profiles.embedded_target_selected = true;
    });
    disconnected.frame(0.31);
    disconnected.frame(0.5);
    let (x, y) = disconnected.find(CONNECT).expect("Connection control");
    let avatar = disconnected.presented(CONNECT).unwrap().0;
    disconnected.pointer_down(x, y);
    disconnected.pointer_up(x, y);
    for step in 31..=48 {
        disconnected.frame(f64::from(step) / 60.0);
        assert_eq!(disconnected.presented(CONNECT).unwrap().0, avatar);
        assert_eq!(
            disconnected
                .presented(WORKSTATION)
                .expect("Workstation control during Connect expansion")
                .0,
            workstation
        );
    }
    assert_status_check_fully_visible(&disconnected, "workstation-connection-embedded");
    let (x, y) = disconnected
        .find("workstation-connection-embedded")
        .expect("Embedded setup option");
    disconnected.pointer_down(x, y);
    disconnected.pointer_up(x, y);
    disconnected.frame(0.81);
    assert!(disconnected.state.startup.active());
    assert!(!disconnected.state.settings_open);
    assert!(disconnected.find("startup-folder-grid").is_some());
    assert!(!disconnected.state.setup_gateway);
    disconnected.key(rune::KeyEvent {
        key: rune::Key::Escape,
        mods: rune::Mods::default(),
    });
    disconnected.frame(0.82);
    assert!(!disconnected.state.startup.active());

    let (x, y) = disconnected
        .find("nav-workstation")
        .expect("Workstation Home logo");
    disconnected.pointer_down(x, y);
    disconnected.pointer_up(x, y);
    disconnected.frame(0.83);
    assert!(!disconnected.state.setup_gateway);
    assert_eq!(disconnected.state.page, Page::Workstation);

    disconnected.update(|state, _| state.navigate(Page::Brain));
    disconnected.frame(0.84);
    assert_eq!(
        disconnected.state.page,
        Page::Workstation,
        "disconnected navigation cannot enter hidden deployment pages"
    );
    assert_eq!(
        disconnected.state.connection.status,
        ConnectionStatus::Disconnected
    );
    assert!(disconnected.state.intents.is_empty());
    assert!(disconnected.find("fixture-marker").is_some());

    let mut connected = Runtime::new(
        registered_fixture(),
        app::view,
        (1180.0, 780.0),
        Env {
            system_dark: true,
            scale: 1.0,
        },
    );
    connected.frame(0.0);
    assert!(connected.find("sidebar-context-footer").is_none());
    assert!(connected.find("sidebar-operations-heading").is_none());
    assert!(connected.find("deployment").is_none());
    assert!(connected.find("gateway-status-header").is_none());
    assert!(connected.find("connection-editor").is_none());
    assert!(connected.find("connect-id").is_none());
    assert!(connected.find("workstation-registration-tag").is_none());
    assert!(connected.find("nav-atlas").is_none());
    let connected_tree = connected.accessibility_json().to_string();
    assert!(!connected_tree.contains("News Cycles"));
    assert!(!connected_tree.contains("Connect ID"));
    assert!(!connected_tree.contains("Gateway connected"));
    assert!(!connected_tree.contains("synthetic-registration"));
    for (key, title) in [
        ("nav-brain", "Data"),
        ("nav-vault", "Vault"),
        ("nav-models", "Roles"),
        ("nav-tools", "Tools"),
        ("nav-jobs", "Jobs"),
    ] {
        assert!(connected.elements().iter().any(|element| {
            element.key.as_deref() == Some(key) && element.label.as_deref() == Some(title)
        }));
    }
    let hidden_connect_id = connected
        .state
        .registration
        .context
        .as_ref()
        .expect("registered fixture context")
        .connect_id
        .to_string();
    assert!(!connected_tree.contains(&hidden_connect_id));
    assert!(connected.find("nav-workstation").is_some());
    assert!(connected.find("nav-setup").is_none());
    assert!(connected.find("nav-seed").is_none());
    for page in Page::ALL.into_iter().filter(|page| *page != Page::Seed) {
        let key = format!("nav-{}", page.key());
        let (x, y) = connected
            .find(&key)
            .expect("each connected page has a real sidebar control");
        connected.pointer_down(x, y);
        connected.pointer_up(x, y);
        connected.frame(1.0 / 60.0);
        assert_eq!(connected.state.page, page);
        if page != Page::Workstation {
            assert!(
                !connected
                    .accessibility_json()
                    .to_string()
                    .contains("synthetic-deployment"),
                "deployment ID stays restricted to Settings General's Backend group"
            );
        }
    }
}

#[test]
fn native_destination_shortcuts_select_only_current_pages_at_both_widths() {
    for size in [(1180.0, 780.0), (640.0, 480.0)] {
        let mut state = registered_fixture();
        state
            .connection
            .capabilities
            .as_mut()
            .expect("fixture capabilities")
            .features
            .extend(["atlas-cycles".into(), "atlas-cycle-history-v1".into()]);
        let mut runtime = Runtime::new(
            state,
            app::view,
            size,
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.on_key = app::spec().on_key;
        runtime.frame(0.0);
        let destinations = [
            ('1', Page::Seed),
            ('2', Page::Brain),
            ('3', Page::Tools),
            ('4', Page::Models),
            ('5', Page::Jobs),
            ('6', Page::Vault),
        ];
        for (index, (digit, page)) in destinations.into_iter().enumerate() {
            runtime.key(rune::KeyEvent {
                key: rune::Key::Command(digit),
                mods: rune::Mods::default(),
            });
            runtime.frame((index + 1) as f64 / 60.0);
            assert_eq!(runtime.state.page, page, "shortcut {digit} at {size:?}");
            assert!(!runtime
                .accessibility_json()
                .to_string()
                .contains("News Cycles"));
        }
    }
}

#[test]
fn tool_box_and_vault_load_their_own_catalogs() {
    let mut state = registered_fixture();
    state.tool_search = TextEdit::new("domain");
    state.vault_search = TextEdit::new("search provider");

    for (page, expected) in [
        (Page::Tools, ReadKind::Tools),
        (Page::Vault, ReadKind::Profile),
    ] {
        state.intents.clear();
        state.navigate(page);
        let reads: Vec<_> = state
            .intents
            .iter()
            .filter_map(|intent| match intent {
                Intent::BackendRead { kind } => Some(*kind),
                _ => None,
            })
            .collect();
        assert_eq!(reads, [expected]);
    }

    assert_eq!(state.tool_search.text, "domain");
    assert_eq!(state.vault_search.text, "search provider");
}

#[test]
fn destination_change_clears_old_gateway_data_and_rejects_queued_reply() {
    let mut state = State::fixture();
    state.connection.status = ConnectionStatus::Connected;
    state.brain.query = TextEdit::new("sensitive old query");
    state.tool_search = TextEdit::new("old tool query");
    state.vault_search = TextEdit::new("old provider query");
    let previous_epoch = state.connection.epoch;
    state.disconnect();
    state.complete_connection(previous_epoch, Err("stale reply".into()));
    assert_eq!(state.connection.status, ConnectionStatus::Disconnected);
    assert!(state.brain.query.text.is_empty());
    assert!(state.tool_search.text.is_empty());
    assert!(state.vault_search.text.is_empty());
    assert!(state.client.is_none());
    assert!(state.connection.capabilities.is_none());
}

#[test]
fn search_coalesces_edits_rejects_stale_reply_and_never_searches_empty_input() {
    let mut brain = Brain {
        query: TextEdit::new("Harbor"),
        ..Brain::default()
    };
    brain.edited(0.0);
    let stale = brain.query_revision();
    brain.in_flight = true;
    brain.query = TextEdit::new("Harbor Union");
    brain.edited(0.1);
    brain.complete_search(
        stale,
        Ok(ActorSearchResponse::new(
            Vec::new(),
            IndexStatus::unknown("fixture".into()),
        )),
    );
    assert!(matches!(brain.results, Load::Pending));
    assert!(!brain.in_flight);
    assert_eq!(brain.pending_at, Some(0.30000000000000004));
    brain.query = TextEdit::new("");
    brain.edited(0.2);
    assert!(brain.pending_at.is_none());
    assert!(matches!(brain.results, Load::Idle));
}

#[test]
fn newer_selection_fences_old_dossier_completion() {
    let mut brain = Brain {
        detail_revision: 3,
        dossier: Load::Loading,
        ..Brain::default()
    };
    brain.complete_dossier(2, Err("old actor".into()));
    assert!(matches!(brain.dossier, Load::Loading));
}

fn workspace(name: &str) -> WorkspaceRow {
    WorkspaceRow {
        name: name.into(),
        path: format!("/fixture/.fleetworks/{name}").into(),
        marker: format!("synthetic-{name}"),
        protected_default: name == "default",
        state: WorkspaceState::Local,
        bindings: Vec::new(),
    }
}

pub(crate) fn registered_fixture() -> State {
    let mut state = State::fixture();
    state.connection_profiles.embedded_target_selected = true;
    state.connection.status = ConnectionStatus::Connected;
    let mut capabilities = Capabilities::default();
    capabilities.deployment_id = Some("synthetic-deployment".into());
    capabilities.permissions = vec![
        Permission::ReadBackend,
        Permission::ReadWorkstationActivity,
        Permission::MaintainBackend,
        Permission::ManageConfiguration,
    ];
    state.connection.capabilities = Some(capabilities);
    state.change_workspace(workspace("default"));
    let receipt = RegistrationReceipt::new(
        "synthetic-deployment".into(),
        "synthetic-node".into(),
        "synthetic-registration".into(),
        Some("192.0.2.42".parse().expect("fixture IP")),
        1,
    );
    state.registration.context = Some(
        RegisteredContext::new(
            receipt,
            1,
            1,
            "synthetic-config".into(),
            "synthetic-access".into(),
        )
        .expect("fixture context"),
    );
    state
}

#[test]
fn folder_only_switch_keeps_global_drafts_and_fences_future_origin() {
    let mut state = registered_fixture();
    state.brain.query = TextEdit::new("global actor draft");
    state.backend.tool_inputs = TextEdit::new("{\"email\":\"fixture@example.test\"}");
    let old_revision = state.origin_revision;
    state.change_workspace(workspace("research"));
    assert_eq!(state.brain.query.text, "global actor draft");
    assert_eq!(
        state.backend.tool_inputs.text,
        "{\"email\":\"fixture@example.test\"}"
    );
    assert!(state.registration.context.is_none());
    assert!(state.origin_revision > old_revision);
    assert!(matches!(state.backend.jobs, Load::Idle));
    assert!(state.maintenance.confirmation.is_none());
}

#[test]
fn global_reads_do_not_require_folder_but_activity_never_falls_back_to_global() {
    let mut state = registered_fixture();
    state.invalidate_origin();
    state.page = Page::Models;
    state.refresh_page();
    assert_eq!(
        state.intents,
        vec![
            Intent::BackendRead {
                kind: ReadKind::Models
            },
            Intent::BackendRead {
                kind: ReadKind::Profile
            }
        ]
    );
    state.page = Page::Jobs;
    state.refresh_page();
    assert!(matches!(state.backend.jobs, Load::Failed(_)));
    assert_eq!(
        state.intents.len(),
        2,
        "missing registration cannot issue an unscoped activity request"
    );
}

#[test]
fn cross_page_job_link_uses_registered_activity_and_exact_job_detail() {
    let mut state = registered_fixture();
    state.open_job("synthetic-job");
    assert_eq!(state.page, Page::Jobs);
    assert_eq!(state.backend.selected_job.as_deref(), Some("synthetic-job"));
    assert_eq!(
        state.intents,
        vec![
            Intent::BackendRead {
                kind: ReadKind::Jobs
            },
            Intent::BackendRead {
                kind: ReadKind::JobDetail
            }
        ]
    );
    state.invalidate_origin();
    let requests = state.intents.len();
    state.open_job("synthetic-other-node-job");
    assert_eq!(
        state.intents.len(),
        requests,
        "a link cannot manufacture an origin after context invalidation"
    );
}

#[test]
fn roles_keeps_provider_drafts_out_of_its_accessibility_tree() {
    let mut state = registered_fixture();
    state.page = Page::Models;
    state.backend.profile = Load::Ready(crate::backend::ProfileSnapshot {
        configuration_revision: 1,
        configuration_format: 1,
        accounts: vec![crate::backend::AccountMetadata {
            id: "synthetic-account".into(),
            provider: "local".into(),
            base_url: "http://127.0.0.1:11434".into(),
            model: "synthetic-model".into(),
            has_api_key: true,
            credential_reference: "account:synthetic-account".into(),
        }],
        tool_credentials: Vec::new(),
        setup_required: true,
        portable_schema_version: 4,
    });
    state.configuration.account_id = TextEdit::new("synthetic-account");
    state.configuration.account_provider = TextEdit::new("local");
    state.configuration.account_base_url = TextEdit::new("http://127.0.0.1:11434");
    state
        .configuration
        .account_api_key
        .replace_text("synthetic-secret-that-must-stay-masked");
    state.preview_provider_account();
    let confirmation = state
        .configuration
        .confirmation
        .as_ref()
        .expect("real provider form confirmation");
    assert!(!confirmation
        .change
        .summary()
        .contains("synthetic-secret-that-must-stay-masked"));
    let mut runtime = Runtime::new(
        state,
        app::view,
        (1180.0, 2600.0),
        Env {
            system_dark: true,
            scale: 1.0,
        },
    );
    runtime.frame(0.0);
    assert!(runtime.find("account-api-key/value/input").is_none());
    assert!(runtime.find("account-preview").is_none());
    let accessibility = runtime.accessibility_json().to_string();
    assert!(!accessibility.contains("Providers & Keys"));
    assert!(
        !accessibility.contains("synthetic-secret-that-must-stay-masked"),
        "assistive output must not expose the entered key"
    );
    runtime.state.invalidate_origin();
    assert!(
        runtime.state.configuration.confirmation.is_none(),
        "authority changes invalidate pending confirmations"
    );
    assert!(
        runtime.state.configuration.account_api_key.text
            == "synthetic-secret-that-must-stay-masked",
        "authority invalidation preserves the unsaved provider draft while clearing consent"
    );
}

#[test]
fn direct_models_navigation_observes_configuration_before_any_mutation() {
    let mut state = registered_fixture();
    assert!(
        state.configuration_revision().is_none(),
        "fresh connection has no previous model/profile snapshot"
    );
    state.intents.clear();
    state.navigate(Page::Models);
    assert!(
        state.intents.iter().any(|intent| matches!(
            intent,
            Intent::BackendRead {
                kind: ReadKind::Models
            }
        )),
        "Models must request its required configuration on entry"
    );
    assert!(
        !state.intents.iter().any(|intent| matches!(
            intent,
            Intent::SubmitInteractive { .. }
                | Intent::PostInteractive { .. }
                | Intent::PostJobAction { .. }
        )),
        "view entry observes state and never submits work"
    );
}

#[test]
fn changing_model_after_variant_edit_prunes_only_inactive_pending_updates() {
    let mut state = registered_fixture();
    state.backend.models = Load::Ready(serde_json::from_value(serde_json::json!({
        "configuration_revision":7,"roles":["brain_summary"],
        "defaults":{"brain_summary":{"provider":"local","model":"model-a","account":"saved","fallbacks":[{"provider":"local","model":"fallback-c","account":"saved"}]}},
        "catalog":[{"provider":"local","model":"model-a","account":"saved","efforts":["high"]},{"provider":"local","model":"model-b","account":"saved","efforts":[]},{"provider":"local","model":"fallback-c","account":"saved","efforts":["low"]}],
        "model_variants":{"atlas_analyst|local|unrelated":"medium"}
    })).expect("backend model snapshot"));
    state.edit_model_role("brain_summary");
    state.select_model_variant("high");
    state
        .configuration
        .variant_updates
        .insert("brain_summary|local|fallback-c".into(), Some("low".into()));
    assert!(state
        .configuration
        .variant_updates
        .contains_key("brain_summary|local|model-a"));
    state.select_catalog_model("model-b · saved");
    state.preview_model_role(false);
    let confirmation = state
        .configuration
        .confirmation
        .as_ref()
        .expect("valid final-route confirmation");
    let crate::configuration::ConfigurationChange::ModelRole(request) = &confirmation.change else {
        panic!("model role change")
    };
    assert_eq!(request.primary.as_ref().expect("primary").model, "model-b");
    assert!(!request
        .variant_updates
        .contains_key("brain_summary|local|model-a"));
    assert_eq!(
        request
            .variant_updates
            .get("brain_summary|local|fallback-c"),
        Some(&Some("low".into()))
    );
    let Load::Ready(defaults) = &state.backend.models else {
        panic!("unchanged snapshot")
    };
    assert_eq!(
        defaults
            .model_variants
            .get("atlas_analyst|local|unrelated")
            .map(String::as_str),
        Some("medium")
    );
    state.confirm_configuration();
    assert!(state.intents.iter().any(|intent| matches!(
        intent,
        Intent::Configuration {
            action: crate::configuration::ConfigurationAction::ModelRole
        }
    )));
}

#[test]
fn setup_advanced_toggle_switch_reveals_and_hides_readiness_checks() {
    use fleetworks_contracts::readiness::ReadinessCheck;
    use fleetworks_contracts::readiness::ReadinessCheckId;
    use fleetworks_contracts::readiness::ReadinessState;
    use fleetworks_contracts::readiness::WorkstationReadiness;

    let mut state = registered_fixture();
    state.setup_gateway = true;
    let mut gateway = ReadinessCheck::new(
        ReadinessCheckId::Gateway,
        ReadinessState::Ready,
        "ok".into(),
        "Synthetic gateway probe".into(),
        "2026-01-01T00:00:00Z".into(),
    );
    gateway.fresh_for_ms = 60_000;
    state.readiness = Load::Ready(WorkstationReadiness::new(
        "synthetic-deployment".into(),
        "2026-01-01T00:00:00Z".into(),
        vec![gateway],
    ));
    state.readiness_received_at = Some(0.0);
    let mut runtime = Runtime::new(
        state,
        app::view,
        (1180.0, 780.0),
        Env {
            system_dark: true,
            scale: 1.0,
        },
    );
    runtime.frame(0.0);
    assert!(!runtime.state.setup_advanced_open);
    assert!(
        !runtime
            .accessibility_json()
            .to_string()
            .contains("Gateway: Ready"),
        "readiness checks stay collapsed behind the Switch until toggled"
    );

    runtime.update(|_, tx| tx.scroll_into_view("setup-advanced-toggle"));
    runtime.frame(1.0 / 60.0);
    let (x, y) = runtime
        .find("setup-advanced-toggle/switch")
        .expect("setup advanced readiness Switch");
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.frame(2.0 / 60.0);
    assert!(runtime.state.setup_advanced_open);
    assert!(runtime
        .accessibility_json()
        .to_string()
        .contains("Gateway: Ready"));

    runtime.update(|_, tx| tx.blur());
    runtime.frame(3.0 / 60.0);
    assert!(!status_check_element(&runtime, "setup-advanced-toggle/switch").focused);
    let (x, y) = runtime
        .find("setup-advanced-toggle")
        .expect("the original readiness row remains a pointer target");
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.frame(4.0 / 60.0);
    assert!(!runtime.state.setup_advanced_open);
    assert!(status_check_element(&runtime, "setup-advanced-toggle/switch").focused);
    assert!(!runtime
        .accessibility_json()
        .to_string()
        .contains("Gateway: Ready"));
}

fn compact_connected_setup_readiness_toggle(kind: fleetworks_workstation::native::BackendKind) {
    use fleetworks_contracts::readiness::ReadinessCheck;
    use fleetworks_contracts::readiness::ReadinessCheckId;
    use fleetworks_contracts::readiness::ReadinessState;
    use fleetworks_contracts::readiness::WorkstationReadiness;
    use fleetworks_workstation::native::BackendKind;

    let mut state = registered_fixture();
    state.backend_kind = kind;
    state.setup_gateway = true;
    if kind == BackendKind::Local {
        state.connection.origin = TextEdit::new("local://embedded");
    }
    let mut gateway = ReadinessCheck::new(
        ReadinessCheckId::Gateway,
        ReadinessState::Ready,
        "ok".into(),
        "Synthetic gateway probe".into(),
        "2026-01-01T00:00:00Z".into(),
    );
    gateway.fresh_for_ms = 60_000;
    state.readiness = Load::Ready(WorkstationReadiness::new(
        "synthetic-deployment".into(),
        "2026-01-01T00:00:00Z".into(),
        vec![gateway],
    ));
    state.readiness_received_at = Some(0.0);

    let mut runtime = Runtime::new(
        state,
        app::view,
        (640.0, 480.0),
        Env {
            system_dark: true,
            scale: 1.0,
        },
    );
    runtime.frame(0.0);
    runtime.frame(1.0 / 60.0);
    assert!(runtime.find("gateway-setup-body").is_some());
    assert!(runtime.state.connected());
    assert!(runtime.state.registration.context.is_some());

    let key = "setup-advanced-toggle/switch";
    runtime.update(|_, tx| tx.scroll_into_view("setup-advanced-toggle"));
    runtime.frame(3.0 / 60.0);
    let elements = runtime.elements();
    let switch = elements
        .iter()
        .find(|element| element.path.ends_with(key))
        .expect("actual readiness switch");
    let copy = elements
        .iter()
        .find(|element| {
            element
                .path
                .ends_with("setup-advanced-toggle/copy/description")
        })
        .expect("visible readiness switch description");
    assert_eq!(switch.role, "switch");
    assert_eq!(switch.label.as_deref(), Some("Status checks · 1 passed"),);
    assert_eq!(
        switch.visible, switch.rect,
        "entire {kind:?} switch must fit"
    );
    assert_eq!(
        copy.visible, copy.rect,
        "entire {kind:?} description must fit"
    );
    assert!(switch.rect[2] >= 44.0 && switch.rect[3] >= 32.0);
    let [x, y, w, h] = switch.rect;
    assert!(x >= 0.0 && y >= 0.0 && x + w <= 640.0 && y + h <= 480.0);
    assert!(!runtime.state.setup_advanced_open);

    // Press the switch itself, rather than the centre of its enclosing row.
    let (x, y) = runtime.find(key).expect("switch pointer target");
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.frame(4.0 / 60.0);
    assert!(runtime.state.setup_advanced_open);
    assert!(runtime
        .accessibility_json()
        .to_string()
        .contains("Gateway: Ready"));

    runtime.update(|_, tx| tx.focus("setup-advanced-toggle", true));
    runtime.frame(5.0 / 60.0);
    assert!(runtime
        .elements()
        .iter()
        .any(|element| element.path.ends_with(key) && element.focused));
    runtime.key(rune::KeyEvent {
        key: rune::Key::Text(" ".into()),
        mods: rune::Mods::default(),
    });
    runtime.frame(6.0 / 60.0);
    assert!(!runtime.state.setup_advanced_open);
    assert!(!runtime
        .accessibility_json()
        .to_string()
        .contains("Gateway: Ready"));
}

#[test]
fn compact_connected_embedded_setup_keeps_readiness_switch_usable() {
    compact_connected_setup_readiness_toggle(fleetworks_workstation::native::BackendKind::Local);
}

#[test]
fn compact_connected_distributed_setup_keeps_readiness_switch_usable() {
    compact_connected_setup_readiness_toggle(fleetworks_workstation::native::BackendKind::Remote);
}

#[test]
fn status_checks_share_the_compact_keyboard_disclosures_and_keep_the_blocker_visible() {
    use fleetworks_contracts::context::JobOrigin;
    use fleetworks_contracts::context::OriginSource;
    use fleetworks_contracts::readiness::MaintenanceOperation;
    use fleetworks_contracts::readiness::MaintenanceReceipt;
    use fleetworks_contracts::readiness::ReadinessCheck;
    use fleetworks_contracts::readiness::ReadinessCheckId;
    use fleetworks_contracts::readiness::ReadinessState;
    use fleetworks_contracts::readiness::WorkstationReadiness;
    use fleetworks_workstation::native::BackendKind;

    const OBSERVED: &str = "2026-01-01T00:00:00Z";
    const CRITICAL: &str = "readiness-critical-action";
    const SECTION: &str = "status-checks-toggle/trigger";
    const SETUP_SWITCH: &str = "setup-advanced-toggle/switch";
    const FAILED_ROW: &str = "readiness-trigger-jobs";
    const FAILED_DETAIL: &str = "readiness-details-jobs";
    const FAILED_ACTION: &str = "readiness-action-jobs";
    const ACTOR_ROW: &str = "readiness-trigger-actor_search";
    const PASSED_ROW: &str = "readiness-trigger-gateway";

    let check = |id, state, reason: &str, explanation: &str| {
        let mut check = ReadinessCheck::new(
            id,
            state,
            reason.to_owned(),
            explanation.to_owned(),
            OBSERVED.to_owned(),
        );
        check.fresh_for_ms = 60_000;
        check
    };
    let mut unverified = check(
        ReadinessCheckId::Datastore,
        ReadinessState::Ready,
        "datastore_unverified",
        "An earlier gateway response marked the datastore ready.",
    );
    unverified.fresh_for_ms = 0;
    let checks = vec![
        check(
            ReadinessCheckId::Gateway,
            ReadinessState::Ready,
            "gateway_reachable",
            "The synthetic gateway accepted the workstation registration.",
        ),
        unverified,
        check(
            ReadinessCheckId::Brain,
            ReadinessState::Unknown,
            "brain_pending",
            "The query service has yet to be checked.",
        ),
        check(
            ReadinessCheckId::ActorSearch,
            ReadinessState::Running,
            "index_catching_up",
            "The index projection is converging on the current checkpoint.",
        ),
        check(
            ReadinessCheckId::ActorCatalog,
            ReadinessState::Ready,
            "catalog_ready",
            "The actor catalog is seeded and ready.",
        ),
        check(
            ReadinessCheckId::Jobs,
            ReadinessState::NotReady,
            "process_not_ready",
            "The Jobs service reported that its dispatcher was not ready.",
        ),
    ];

    for (kind, setup, disclosure) in [
        (BackendKind::Remote, false, SECTION),
        (BackendKind::Local, true, SETUP_SWITCH),
        (BackendKind::Remote, true, SETUP_SWITCH),
    ] {
        let mut state = registered_fixture();
        state.backend_kind = kind;
        state.setup_gateway = setup;
        if kind == BackendKind::Local {
            state.connection.origin = TextEdit::new("local://embedded");
        }
        let context = state.registration.context.as_ref().unwrap();
        let mut readiness = WorkstationReadiness::new(
            context.deployment_id.clone(),
            OBSERVED.into(),
            checks.clone(),
        );
        readiness.registration = Some(RegistrationReceipt::new(
            context.deployment_id.clone(),
            context.workstation_id.clone(),
            context.registration_id.clone(),
            None,
            context.registration_revision,
        ));
        state.complete_readiness(Ok(readiness));
        let mut runtime = Runtime::new(
            state,
            app::view,
            (640.0, 480.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.reduced_motion = true;
        let mut frame = 0;
        tick_status_checks(&mut runtime, &mut frame);

        let summary = status_check_element(&runtime, disclosure).label.unwrap();
        if setup {
            assert!(summary.contains("Status checks"), "{summary}");
            assert!(summary.contains("2 passed"), "{summary}");
            assert!(summary.contains("1 failed"), "{summary}");
        } else {
            assert_eq!(summary, "Health · Service failure");
            let region = status_check_element(&runtime, "workstation-status-content");
            assert_eq!(region.role, "region");
            assert_eq!(region.label.as_deref(), Some("Workstation Status"));
            assert!(!runtime.elements().iter().any(|element| {
                matches!(
                    element.text.as_deref(),
                    Some("Workstation status" | "Embedded · Connected")
                )
            }));
        }
        assert_eq!(runtime.find(FAILED_ROW).is_some(), !setup);
        assert!(runtime.find(FAILED_DETAIL).is_none());

        if setup {
            let critical = assert_status_check_fully_visible(&runtime, CRITICAL);
            assert_eq!(critical.scrolled, [0.0, 0.0], "{kind:?}, setup={setup}");
            assert_eq!(critical.label.as_deref(), Some("Refresh checks"));
            assert!(critical.focusable);
            focus_status_check(&mut runtime, CRITICAL, &mut frame);
            runtime.state.intents.clear();
            press_status_check(&mut runtime, &mut frame);
            assert!(runtime.state.intents.contains(&Intent::Readiness));
            assert!(runtime.find(FAILED_ROW).is_none());
        } else {
            assert!(runtime.find(CRITICAL).is_none());
            assert_status_check_fully_visible(&runtime, FAILED_ROW);
        }

        focus_status_check(&mut runtime, disclosure, &mut frame);
        if setup {
            press_status_check(&mut runtime, &mut frame);
        }
        assert!(runtime.find("backend-readiness-checks").is_some());
        assert_eq!(
            runtime.find("readiness-status-table-header").is_some(),
            setup
        );
        assert!(runtime.find(FAILED_DETAIL).is_none());

        let failed = status_check_element(&runtime, FAILED_ROW);
        let actor = status_check_element(&runtime, ACTOR_ROW);
        assert_eq!(failed.label.as_deref(), Some("Jobs: Failed"));
        assert_eq!(
            actor.label.as_deref(),
            Some("Actor search: Background indexing")
        );
        let action = status_check_element(&runtime, FAILED_ACTION);
        assert_eq!(action.role, "button");
        assert_eq!(action.label.as_deref(), Some("View Jobs details"));
        assert!(action.target[0] > failed.target[0]);
        assert!(failed.target[1] < actor.target[1], "{kind:?}");
        assert!(status_check_element(&runtime, "readiness-icon-jobs").rect[2] > 0.0);
        if setup {
            let passed = status_check_element(&runtime, PASSED_ROW);
            assert_eq!(passed.label.as_deref(), Some("Gateway: Ready"));
            assert!(actor.target[1] < passed.target[1], "{kind:?}");
            assert_eq!(
                action.target[0],
                status_check_element(&runtime, "readiness-action-gateway").target[0]
            );
        } else {
            assert!(runtime.find(PASSED_ROW).is_none());
            assert!(runtime.find("workstation-health-next").is_some());
        }
        let unverified = status_check_element(&runtime, "readiness-unsynced-datastore");
        assert!(unverified
            .label
            .as_deref()
            .is_some_and(|label| { label.to_ascii_lowercase().contains("unsynced") }));
        let tree = runtime.accessibility_json().to_string();
        assert!(tree.contains("Datastore observation unsynced."));
        assert!(!tree.contains("process_not_ready"));
        assert!(!tree.contains("The Jobs service reported that its dispatcher was not ready."));

        runtime.key(rune::KeyEvent {
            key: rune::Key::Tab,
            mods: rune::Mods::default(),
        });
        tick_status_checks(&mut runtime, &mut frame);
        assert!(assert_status_check_fully_visible(&runtime, FAILED_ROW).focused);
        focus_status_check(&mut runtime, FAILED_ACTION, &mut frame);
        press_status_check(&mut runtime, &mut frame);
        assert!(runtime.find(FAILED_DETAIL).is_some());
        let action = status_check_element(&runtime, FAILED_ACTION);
        assert!(action.focused);
        assert_eq!(action.label.as_deref(), Some("Hide Jobs details"));
        let tree = runtime.accessibility_json().to_string();
        assert!(tree.contains("process_not_ready"));
        assert!(tree.contains("The Jobs service reported that its dispatcher was not ready."));

        runtime.update(|state, _| {
            let Load::Ready(previous) = &state.readiness else {
                panic!("expected the previous observation");
            };
            let mut next = previous.clone();
            next.checks.reverse();
            let jobs = next
                .checks
                .iter_mut()
                .find(|check| check.id == ReadinessCheckId::Jobs)
                .unwrap();
            jobs.explanation = "The Jobs service still reports its dispatcher as not ready.".into();
            state.complete_readiness(Ok(next));
        });
        tick_status_checks(&mut runtime, &mut frame);
        assert!(status_check_element(&runtime, FAILED_ACTION).focused);
        assert!(runtime.find(FAILED_DETAIL).is_some());
        assert!(runtime
            .accessibility_json()
            .to_string()
            .contains("The Jobs service still reports its dispatcher as not ready."));

        runtime.update(|_, tx| tx.scroll_into_view(FAILED_DETAIL));
        tick_status_checks(&mut runtime, &mut frame);
        assert_status_check_fully_visible(&runtime, FAILED_DETAIL);

        runtime.update(|state, _| {
            let origin = JobOrigin::new(
                state.registration.context.as_ref().unwrap(),
                OriginSource::Native,
                "synthetic-reindex-request".into(),
                OBSERVED.into(),
                0,
                Vec::new(),
            );
            state.maintenance.receipt = Load::Ready(MaintenanceReceipt::new(
                "synthetic-reindex".into(),
                MaintenanceOperation::ReindexActors,
                origin,
                None,
                false,
            ));
        });
        tick_status_checks(&mut runtime, &mut frame);
        assert_eq!(
            status_check_element(&runtime, ACTOR_ROW).label.as_deref(),
            Some("Actor search: Checking")
        );

        focus_status_check(&mut runtime, disclosure, &mut frame);
        press_status_check(&mut runtime, &mut frame);
        assert!(runtime.find(FAILED_ROW).is_none());
        runtime.update(|_, tx| tx.scroll_into_view(CRITICAL));
        tick_status_checks(&mut runtime, &mut frame);
        if setup {
            assert_status_check_fully_visible(&runtime, CRITICAL);
        }
    }
}

#[test]
fn workstation_health_pages_keep_check_identity_across_navigation_and_resize() {
    use fleetworks_contracts::readiness::ReadinessCheck;
    use fleetworks_contracts::readiness::ReadinessCheckId;
    use fleetworks_contracts::readiness::ReadinessState;
    use fleetworks_contracts::readiness::WorkstationReadiness;

    const OBSERVED: &str = "2026-01-01T00:00:00Z";
    const PREV: &str = "workstation-health-previous";
    const NEXT: &str = "workstation-health-next";
    const FIRST: &str = "workstation-health-page-1";
    const SECOND: &str = "workstation-health-page-2";
    const JOBS: &str = "readiness-trigger-jobs";
    const CATALOG: &str = "readiness-trigger-actor_catalog";

    let mut state = registered_fixture();
    let checks = [
        (ReadinessCheckId::Jobs, ReadinessState::NotReady),
        (ReadinessCheckId::ActorSearch, ReadinessState::Running),
        (ReadinessCheckId::Gateway, ReadinessState::Ready),
        (ReadinessCheckId::Datastore, ReadinessState::Ready),
        (ReadinessCheckId::Registration, ReadinessState::Ready),
        (ReadinessCheckId::ActorCatalog, ReadinessState::Ready),
    ]
    .into_iter()
    .map(|(id, status)| {
        let mut check = ReadinessCheck::new(
            id,
            status,
            "synthetic_check".into(),
            "Current workstation observation.".into(),
            OBSERVED.into(),
        );
        check.fresh_for_ms = 60_000;
        check
    })
    .collect();
    let context = state.registration.context.as_ref().unwrap();
    let mut readiness =
        WorkstationReadiness::new(context.deployment_id.clone(), OBSERVED.into(), checks);
    readiness.registration = Some(RegistrationReceipt::new(
        context.deployment_id.clone(),
        context.workstation_id.clone(),
        context.registration_id.clone(),
        None,
        context.registration_revision,
    ));
    state.complete_readiness(Ok(readiness));

    let mut runtime = Runtime::new(state, app::view, (640.0, 480.0), Env::new(true, 1.0));
    runtime.set_system_reduced_motion(true);
    let mut frame = 0;
    tick_status_checks(&mut runtime, &mut frame);
    tick_status_checks(&mut runtime, &mut frame);
    assert!(runtime.find(JOBS).is_some());
    assert!(runtime.find(CATALOG).is_none());
    assert!(runtime.find("workstation-health-pagination").is_some());
    let footer_x = |runtime: &Runtime<State>, key| status_check_element(runtime, key).rect[0];
    assert!(footer_x(&runtime, PREV) < footer_x(&runtime, FIRST));
    assert!(footer_x(&runtime, FIRST) < footer_x(&runtime, SECOND));
    assert!(footer_x(&runtime, SECOND) < footer_x(&runtime, NEXT));

    focus_status_check(&mut runtime, NEXT, &mut frame);
    press_status_check(&mut runtime, &mut frame);
    assert!(runtime.find(JOBS).is_none());
    assert!(runtime.find(CATALOG).is_some());
    focus_status_check(&mut runtime, PREV, &mut frame);
    press_status_check(&mut runtime, &mut frame);
    assert!(runtime.find(JOBS).is_some());

    let dot = assert_status_check_fully_visible(&runtime, SECOND);
    let [left, top, width, height] = dot.rect;
    runtime.pointer_down(left + width / 2.0, top + height / 2.0);
    runtime.pointer_up(left + width / 2.0, top + height / 2.0);
    tick_status_checks(&mut runtime, &mut frame);
    assert!(runtime.find(CATALOG).is_some());
    focus_status_check(&mut runtime, FIRST, &mut frame);
    press_status_check(&mut runtime, &mut frame);

    runtime.update(|state, tx| {
        state.reveal_readiness_check(ReadinessCheckId::ActorCatalog, tx);
    });
    tick_status_checks(&mut runtime, &mut frame);
    assert!(runtime.find("readiness-details-actor_catalog").is_some());

    runtime.set_viewport((1600.0, 900.0), 2.0);
    tick_status_checks(&mut runtime, &mut frame);
    tick_status_checks(&mut runtime, &mut frame);
    let health = status_check_element(&runtime, "workstation-health-card");
    let active = status_check_element(&runtime, "workstation-active-work");
    let activity = status_check_element(&runtime, "workstation-activity");
    assert!(health.rect[1] + health.rect[3] <= active.rect[1]);
    assert_eq!(active.rect[1], activity.rect[1]);
    assert!(active.rect[0] + active.rect[2] <= activity.rect[0]);
    assert!(runtime.find(CATALOG).is_some());

    runtime.update(|state, _| {
        let Load::Ready(previous) = &state.readiness else {
            panic!("expected the previous observation");
        };
        let mut next = previous.clone();
        next.checks
            .retain(|check| check.id == ReadinessCheckId::Jobs);
        state.complete_readiness(Ok(next));
    });
    tick_status_checks(&mut runtime, &mut frame);
    assert!(runtime.find(JOBS).is_some());
    assert!(runtime.find("workstation-health-pagination").is_none());
}

#[test]
fn desktop_status_health_cells_align_and_expose_the_granted_row_action() {
    use fleetworks_contracts::readiness::ReadinessAction;
    use fleetworks_contracts::readiness::ReadinessActionId;
    use fleetworks_contracts::readiness::ReadinessCheck;
    use fleetworks_contracts::readiness::ReadinessCheckId;
    use fleetworks_contracts::readiness::ReadinessState;
    use fleetworks_contracts::readiness::WorkstationReadiness;

    const OBSERVED: &str = "2026-01-01T00:00:00Z";
    const SEED: &str = "readiness-action-actor_catalog-SeedActors";
    let mut state = registered_fixture();
    state.backend.profile = Load::Ready(crate::backend::ProfileSnapshot {
        configuration_revision: 0,
        configuration_format: 1,
        accounts: vec![],
        tool_credentials: vec![],
        setup_required: false,
        portable_schema_version: 4,
    });
    let mut gateway = ReadinessCheck::new(
        ReadinessCheckId::Gateway,
        ReadinessState::Ready,
        "gateway_reachable".into(),
        "The gateway accepted the request.".into(),
        OBSERVED.into(),
    );
    gateway.fresh_for_ms = 60_000;
    let mut catalog = ReadinessCheck::new(
        ReadinessCheckId::ActorCatalog,
        ReadinessState::NotReady,
        "database_catalog_empty".into(),
        "The catalog is empty at the current checkpoint.".into(),
        OBSERVED.into(),
    );
    catalog.fresh_for_ms = 60_000;
    catalog.actions.push(ReadinessAction::new(
        ReadinessActionId::SeedActors,
        Permission::MaintainBackend,
        true,
    ));
    let mut jobs = ReadinessCheck::new(
        ReadinessCheckId::Jobs,
        ReadinessState::NotReady,
        "process_not_ready".into(),
        "The dispatcher is unavailable.".into(),
        OBSERVED.into(),
    );
    jobs.fresh_for_ms = 60_000;
    let mut readiness = WorkstationReadiness::new(
        "synthetic-deployment".into(),
        OBSERVED.into(),
        vec![gateway, catalog, jobs],
    );
    readiness.registration = Some(RegistrationReceipt::new(
        "synthetic-deployment".into(),
        "synthetic-node".into(),
        "synthetic-registration".into(),
        Some("192.0.2.42".parse().unwrap()),
        1,
    ));
    state.complete_readiness(Ok(readiness));
    let mut runtime = Runtime::new(
        state,
        app::view,
        (1600.0, 900.0),
        Env {
            system_dark: true,
            scale: 1.0,
        },
    );
    runtime.reduced_motion = true;
    let mut frame = 0;
    tick_status_checks(&mut runtime, &mut frame);
    assert!(runtime.find("readiness-critical-action").is_none());
    assert_status_check_fully_visible(&runtime, "readiness-trigger-jobs");
    assert!(runtime.find("workstation-services").is_none());
    assert!(runtime.find("readiness-status-table-header").is_none());
    let catalog_status = status_check_element(&runtime, "readiness-status-actor_catalog");
    let gateway_status = status_check_element(&runtime, "readiness-status-gateway");
    let jobs_status = status_check_element(&runtime, "readiness-status-jobs");
    let mut previous_cell = None;
    for (check, status) in [
        ("jobs", &jobs_status),
        ("actor_catalog", &catalog_status),
        ("gateway", &gateway_status),
    ] {
        let cell = assert_status_check_fully_visible(&runtime, &format!("readiness-{check}"));
        let [left, top, width, height] = cell.rect;
        let icon =
            assert_status_check_fully_visible(&runtime, &format!("readiness-service-icon-{check}"));
        let service = status_check_element(&runtime, &format!("readiness-trigger-{check}"));
        let name = runtime
            .elements()
            .into_iter()
            .find(|element| element.text.is_some() && element.path.starts_with(&service.path))
            .expect("service name");
        if let Some((previous_left, previous_top, previous_width)) = previous_cell {
            assert!(previous_left + previous_width <= left);
            assert_eq!(previous_top, top);
            assert_eq!(previous_width, width);
        }
        previous_cell = Some((left, top, width));
        assert!(left < icon.rect[0]);
        assert!(icon.rect[0] + icon.rect[2] <= name.rect[0]);
        assert!(status.rect[1] >= service.rect[1] + service.rect[3]);
        assert!(status.rect[0] >= left && status.rect[0] + status.rect[2] <= left + width);
        assert!(status.rect[1] + status.rect[3] <= top + height);
        assert!(!icon.focusable);
    }
    assert!(runtime.find("readiness-details-actor_catalog").is_none());
    let seed = status_check_element(&runtime, SEED);
    assert!(seed.focusable);
    assert_eq!(seed.label.as_deref(), Some("Seed DB"));
    assert!(seed.target[0] > catalog_status.target[0]);
    runtime.update(|_, tx| {
        tx.scroll_into_view(SEED);
        tx.focus(SEED, true);
    });
    tick_status_checks(&mut runtime, &mut frame);
    assert!(status_check_element(&runtime, SEED).focused);
    press_status_check(&mut runtime, &mut frame);
    assert_eq!(runtime.state.page, Page::Brain);
    assert!(runtime.find("actor-seed-wizard-dialog").is_some());
    assert!(runtime.state.maintenance.last_request.is_none());

    runtime.update(|state, _| {
        state.navigate(Page::Workstation);
        let Load::Ready(readiness) = &state.readiness else {
            panic!("expected the previous observation");
        };
        let mut next = readiness.clone();
        let catalog = next
            .checks
            .iter_mut()
            .find(|check| check.id == ReadinessCheckId::ActorCatalog)
            .unwrap();
        catalog.state = ReadinessState::Ready;
        catalog.reason_code = "database_catalog_ready".into();
        catalog.explanation = "The catalog is ready at the current checkpoint.".into();
        state.complete_readiness(Ok(next));
    });
    tick_status_checks(&mut runtime, &mut frame);
    tick_status_checks(&mut runtime, &mut frame);
    assert!(runtime.find("actor-seed-wizard-dialog").is_none());
    let jobs_cell = assert_status_check_fully_visible(&runtime, "readiness-jobs");
    let catalog_cell = assert_status_check_fully_visible(&runtime, "readiness-actor_catalog");
    assert_eq!(jobs_cell.target[1], catalog_cell.target[1]);
    assert!(jobs_cell.target[0] + jobs_cell.target[2] <= catalog_cell.target[0]);
    assert!(runtime.find(SEED).is_none());
    const CATALOG_ROW: &str = "readiness-trigger-actor_catalog";
    runtime.update(|_, tx| {
        tx.scroll_into_view(CATALOG_ROW);
        tx.focus(CATALOG_ROW, true);
    });
    tick_status_checks(&mut runtime, &mut frame);
    let catalog_row = status_check_element(&runtime, CATALOG_ROW);
    assert!(catalog_row.focused);
    assert_eq!(catalog_row.visible, catalog_row.rect);
    press_status_check(&mut runtime, &mut frame);
    assert!(runtime.find("readiness-details-actor_catalog").is_some());
    assert!(status_check_element(&runtime, SEED).focusable);
}

fn tick_status_checks(runtime: &mut Runtime<State>, frame: &mut u32) {
    *frame += 1;
    runtime.frame(f64::from(*frame) / 60.0);
}

fn status_check_element(runtime: &Runtime<State>, key: &str) -> rune::ElementInfo {
    runtime
        .elements()
        .into_iter()
        .find(|element| {
            !element.exiting
                && (element.key.as_deref() == Some(key)
                    || element.path.ends_with(&format!("/{key}")))
        })
        .unwrap_or_else(|| panic!("expected element {key}"))
}

fn assert_status_check_fully_visible(runtime: &Runtime<State>, key: &str) -> rune::ElementInfo {
    let element = status_check_element(runtime, key);
    assert_eq!(element.visible, element.rect, "{key} is clipped");
    let [x, y, w, h] = element.rect;
    let [canvas_x, canvas_y, canvas_width, canvas_height] =
        status_check_element(runtime, "native-canvas").rect;
    assert!(w > 0.0 && h > 0.0, "{key}: {element:?}");
    assert!(
        x >= canvas_x
            && y >= canvas_y
            && x + w <= canvas_x + canvas_width + 0.5
            && y + h <= canvas_y + canvas_height + 0.5,
        "{key}: {element:?}",
    );
    element
}

fn focus_status_check(runtime: &mut Runtime<State>, path: &str, frame: &mut u32) {
    // Rune's focus request accepts an element key and chooses its first focusable
    // descendant. The scroll request and assertions can target the exact child path.
    let anchor = path.split_once('/').map_or(path, |(key, _)| key);
    runtime.update(move |_, tx| {
        tx.scroll_into_view(path);
        tx.focus(anchor, true);
    });
    tick_status_checks(runtime, frame);
    assert!(
        assert_status_check_fully_visible(runtime, path).focused,
        "expected keyboard focus at {path} within {anchor}",
    );
}

fn press_status_check(runtime: &mut Runtime<State>, frame: &mut u32) {
    runtime.key(rune::KeyEvent {
        key: rune::Key::Text(" ".into()),
        mods: rune::Mods::default(),
    });
    tick_status_checks(runtime, frame);
}

#[test]
fn seed_button_preflight_status_shimmer_and_progressive_disclosure_reflect_state() {
    use crate::app::SeedStage;
    use fleetworks_contracts::readiness::ReadinessAction;
    use fleetworks_contracts::readiness::ReadinessActionId;
    use fleetworks_contracts::readiness::ReadinessCheck;
    use fleetworks_contracts::readiness::ReadinessCheckId;
    use fleetworks_contracts::readiness::ReadinessState;
    use fleetworks_contracts::readiness::WorkstationReadiness;

    let mut state = registered_fixture();
    state.page = Page::Seed;
    let mut gateway = ReadinessCheck::new(
        ReadinessCheckId::Gateway,
        ReadinessState::Ready,
        "ok".into(),
        "Gateway ok".into(),
        "2026-01-01T00:00:00Z".into(),
    );
    gateway.fresh_for_ms = 5000;
    gateway.actions = vec![ReadinessAction::new(
        ReadinessActionId::SeedActors,
        Permission::MaintainBackend,
        true,
    )];
    let mut readiness = WorkstationReadiness::new(
        "synthetic-deployment".into(),
        "2026-01-01T00:00:00Z".into(),
        vec![
            gateway,
            ReadinessCheck::new(
                ReadinessCheckId::Datastore,
                ReadinessState::Unknown,
                "pending".into(),
                "Datastore check pending".into(),
                "2026-01-01T00:00:00Z".into(),
            ),
        ],
    );
    readiness.registration = Some(RegistrationReceipt::new(
        "synthetic-deployment".into(),
        "synthetic-node".into(),
        "synthetic-registration".into(),
        Some("192.0.2.42".parse().expect("fixture IP")),
        1,
    ));
    state.readiness = Load::Ready(readiness);
    state.readiness_received_at = Some(0.0);
    state.backend.profile = Load::Ready(crate::backend::ProfileSnapshot {
        configuration_revision: 0,
        configuration_format: 1,
        accounts: vec![],
        tool_credentials: vec![],
        setup_required: false,
        portable_schema_version: 4,
    });
    let mut runtime = Runtime::new(
        state,
        app::view,
        (1180.0, 780.0),
        Env {
            system_dark: true,
            scale: 1.0,
        },
    );
    runtime.frame(0.0);
    assert!(runtime.find("preflight-gateway").is_none());
    assert!(runtime.find("preflight-datastore").is_none());
    assert!(runtime.find("preflight-dataset").is_none());
    assert!(runtime.find("maintenance-seed").is_some());
    assert!(runtime.find("maintenance-train").is_none());
    assert!(runtime.find("maintenance-reindex").is_some());
    let seed_action = "Local CSV";
    let seed_explanation =
        "Use a CSV to add or update actors. Existing actors outside this CSV are kept.";
    let seed_tree = runtime.accessibility_json().to_string();
    assert!(!seed_tree.contains("Pre-flight Checklist"));
    assert!(seed_tree.contains(&format!("{seed_action} (Ready)")));
    assert!(seed_tree.contains("2. Build Search Index (Unavailable)"));
    assert!(seed_tree.contains(seed_explanation));
    assert!(!seed_tree.contains("Use a training CSV for a Natural candidate."));
    assert!(runtime.find("loading-shimmer").is_none());

    runtime.update(|state, _| state.maintenance.upload = Load::Loading);
    runtime.update(|state, _| {
        state.maintenance.local_dataset = Some(crate::maintenance::LocalDataset {
            path: "/fixture/actors.csv".into(),
            kind: fleetworks_contracts::readiness::DatasetKind::ActorCatalog,
        });
    });
    runtime.frame(0.5 / 60.0);
    let uploading_tree = runtime.accessibility_json().to_string();
    assert!(uploading_tree.contains(&format!("{seed_action} (Uploading…)")));
    assert!(runtime.find("loading-shimmer").is_some());
    runtime.update(|state, _| {
        state.maintenance.upload = Load::Idle;
        state.maintenance.local_dataset = None;
    });

    runtime.update(|state, _| state.seed_stage = SeedStage::Maintenance);
    runtime.frame(2.0 / 60.0);
    let reindex_tree = runtime.accessibility_json().to_string();
    assert!(reindex_tree
        .contains("This gateway has not advertised a durable consumer for this operation"));
    assert!(!reindex_tree.contains(seed_explanation));

    runtime.update(|state, _| {
        state.page = Page::Models;
        state.backend.models = Load::Idle;
        state.backend.profile = Load::Idle;
    });
    runtime.frame(3.0 / 60.0);
    let roles_tree = runtime.accessibility_json().to_string();
    assert!(roles_tree.contains("Role assignments have not been observed."));
    assert!(!roles_tree.contains("Providers & Keys"));
}

#[test]
fn settings_backend_exposes_current_registration_and_keeps_metrics_in_the_shell() {
    use crate::workstation_dashboard::HostMetrics;
    use fleetworks_workstation::native::BackendKind;

    let mut state = registered_fixture();
    state.backend_kind = BackendKind::Local;
    state.connection.origin = TextEdit::new("local://embedded");
    state.host_metrics = Load::Loading;
    state.readiness = Load::Loading;
    let context = state.registration.context.clone();
    let mut runtime = Runtime::new(
        state,
        app::view,
        (640.0, 480.0),
        Env {
            system_dark: true,
            scale: 1.0,
        },
    );
    runtime.on_key = app::spec().on_key;
    runtime.reduced_motion = true;
    let mut frame = 0;
    tick_status_checks(&mut runtime, &mut frame);
    assert!(runtime.find("workstation-registration-tag").is_none());
    assert!(runtime.find("workstation-registration-id").is_none());
    assert!(!runtime
        .accessibility_json()
        .to_string()
        .contains("synthetic-registration"));
    assert!(runtime.find("workstation-services").is_none());
    assert!(runtime.find("workstation-jobs-counts").is_none());
    assert!(runtime.find("backend-readiness-checks").is_some());
    assert!(runtime.find("status-checks-toggle/trigger").is_some());
    const SETTINGS: &str = "open-workstation-settings";
    assert!(runtime.find("workstation-diagnostics-toggle").is_none());
    assert!(runtime.find("host-resources-card").is_none());
    assert!(!runtime
        .accessibility_json()
        .to_string()
        .contains("API host resources"));
    let toolbar = status_check_element(&runtime, "toolbar-telemetry");
    assert_eq!(
        toolbar.label.as_deref(),
        Some("Gateway telemetry, CPU —, memory —, disk —")
    );

    runtime.update(|state, _| {
        state.apply_host_metrics(Ok(HostMetrics {
            cpu_percent: Some(0.0),
            disk_percent: Some(42.6),
            ..HostMetrics::default()
        }));
    });
    tick_status_checks(&mut runtime, &mut frame);
    assert_eq!(
        status_check_element(&runtime, "toolbar-telemetry")
            .label
            .as_deref(),
        Some("Gateway telemetry, CPU 0%, memory —, disk 43%"),
    );
    runtime.update(|state, _| state.apply_host_metrics(Err("gateway timed out".into())));
    tick_status_checks(&mut runtime, &mut frame);
    let toolbar = status_check_element(&runtime, "toolbar-telemetry");
    assert_eq!(
        toolbar.label.as_deref(),
        Some("Gateway telemetry, CPU 0%, memory —, disk 43%, stale")
    );
    assert!(toolbar
        .help
        .as_deref()
        .unwrap()
        .contains("Latest refresh failed: gateway timed out"));

    focus_status_check(&mut runtime, SETTINGS, &mut frame);
    press_status_check(&mut runtime, &mut frame);
    assert!(runtime.state.settings_open);
    assert!(runtime.find("settings-backend").is_some());
    assert!(runtime.find("status-checks-toggle/trigger").is_some());
    runtime.update(|_, tx| tx.scroll_into_view("workstation-registration-id"));
    tick_status_checks(&mut runtime, &mut frame);
    assert_status_check_fully_visible(&runtime, "workstation-registration-id");
    let details = runtime.accessibility_json().to_string();
    assert!(details.contains("Registration ID") && details.contains("synthetic-registration"));

    runtime.update(|state, _| {
        state.registration.context = None;
        state.registration.receipt = Load::Loading;
    });
    tick_status_checks(&mut runtime, &mut frame);
    assert!(runtime
        .accessibility_json()
        .to_string()
        .contains("Registering…"));
    assert!(runtime.find("workstation-jobs-counts").is_none());

    runtime.update(move |state, _| {
        state.registration.context = context;
        state.connection.status = ConnectionStatus::Disconnected;
    });
    tick_status_checks(&mut runtime, &mut frame);
    let offline = runtime.accessibility_json().to_string();
    assert!(offline.contains("Unregistered"));
    assert!(!offline.contains("synthetic-registration"));
    assert!(runtime.find("toolbar-telemetry").is_none());
    runtime.key(rune::KeyEvent {
        key: rune::Key::Escape,
        mods: rune::Mods::default(),
    });
    tick_status_checks(&mut runtime, &mut frame);
    assert!(!runtime.state.settings_open);
    assert!(runtime.find("workstation-connection-details").is_none());
    assert!(runtime.find("status-checks-toggle/trigger").is_some());
    assert!(status_check_element(&runtime, SETTINGS).focused);
}

pub(crate) fn brain_search_response_fixture() -> ActorSearchResponse {
    use fleetworks_contracts::search::ActorSearchHit;
    ActorSearchResponse::new(
        ["first", "second"]
            .into_iter()
            .map(|id| ActorSearchHit::new(id.into(), id.into(), 1, "test-generation".into()))
            .collect(),
        IndexStatus::unknown("2026-01-01T00:00:00Z".into()),
    )
}

fn brain_results_fixture() -> State {
    let mut state = registered_fixture();
    state.fixture_show_actor_search();
    state.brain.results = Load::Ready(brain_search_response_fixture());
    state.intents.clear();
    state
}

#[test]
fn brain_records_fetch_only_on_expansion_and_fence_collapse_query_and_selection() {
    let mut state = brain_results_fixture();
    assert!(state.intents.is_empty());
    state.toggle_actor(0);
    assert!(
        matches!(state.intents.last(), Some(Intent::Dossier { actor_id }) if actor_id == "first")
    );
    let first = state.brain.detail_revision;
    state.toggle_actor(0);
    assert!(!state.brain.showing_detail);
    assert!(matches!(state.brain.results, Load::Ready(_)));
    state
        .brain
        .complete_dossier(first, Err("late collapsed response".into()));
    assert!(matches!(state.brain.dossier, Load::Idle));
    assert_eq!(state.intents.len(), 1, "collapse must never fetch");
    state.toggle_actor(0);
    let reopened = state.brain.detail_revision;
    state.toggle_actor(1);
    state
        .brain
        .complete_dossier(reopened, Err("late first record".into()));
    assert!(matches!(state.brain.dossier, Load::Loading));
    assert_eq!(state.brain.selected_actor.as_deref(), Some("second"));
    let second = state.brain.detail_revision;
    state
        .brain
        .complete_dossier(second, Err("retryable failure".into()));
    state.brain.highlighted = Some(0);
    state.retry_dossier();
    assert!(
        matches!(state.intents.last(), Some(Intent::Dossier { actor_id }) if actor_id == "second")
    );
    let retry = state.brain.detail_revision;
    state.brain.edited(0.0);
    state.brain.complete_dossier(retry, Err("old query".into()));
    assert!(!state.brain.showing_detail);
    assert!(matches!(state.brain.dossier, Load::Idle));
}

#[test]
fn brain_real_result_disclosure_preserves_list_at_compact_and_wide_sizes() {
    for size in [(640.0, 480.0), (1280.0, 800.0)] {
        let mut runtime = Runtime::new(
            brain_results_fixture(),
            app::view,
            size,
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.frame(0.0);
        assert!(runtime.find("actor-dossier").is_none());
        assert!(runtime.state.intents.is_empty());
        let (x, y) = runtime
            .find("actor-hit-first")
            .expect("first result trigger");
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(1.0 / 60.0);
        assert!(runtime.find("actor-dossier").is_some());
        let trigger = runtime
            .elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some("actor-hit-first"))
            .expect("disclosure element");
        assert_eq!(
            trigger.expanded,
            Some(true),
            "disclosure announces its state"
        );
        assert!(runtime.find("actor-results").is_some());
        assert!(
            runtime.find("actor-search").is_some(),
            "opening never navigates away from search"
        );
        runtime.update(|_, tx| tx.focus("actor-hit-first", true));
        runtime.frame(1.5 / 60.0);
        runtime.key(rune::KeyEvent {
            key: rune::Key::Enter,
            mods: rune::Mods::default(),
        });
        runtime.frame(2.0 / 60.0);
        assert!(runtime.find("actor-dossier").is_none());
        assert!(runtime.find("actor-hit-second").is_some());
        assert_eq!(
            runtime
                .state
                .intents
                .iter()
                .filter(|intent| matches!(intent, Intent::Dossier { .. }))
                .count(),
            1
        );
    }
}

#[test]
fn holding_enter_in_brain_search_toggles_the_highlighted_dossier_once() {
    let mut state = brain_results_fixture();
    state.brain.highlighted = Some(0);
    let mut runtime = Runtime::new(
        state,
        app::view,
        (1180.0, 800.0),
        Env {
            system_dark: true,
            scale: 1.0,
        },
    );
    runtime.frame(0.0);
    let search_input = |element: &rune::ElementInfo| {
        element.key.as_deref() == Some("input") && element.path.contains("/actor-search/")
    };
    let [x, y, width, height] = runtime
        .elements()
        .into_iter()
        .find(search_input)
        .expect("the real search editor")
        .rect;
    let (x, y) = (x + width / 2.0, y + height / 2.0);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.frame(1.0 / 60.0);
    assert!(runtime
        .elements()
        .iter()
        .any(|element| search_input(element) && element.focused));

    let enter = rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods::default(),
    };
    let revision = runtime.state.brain.detail_revision;
    runtime.key(enter.clone());
    runtime.frame(2.0 / 60.0);
    for step in 3..8 {
        runtime.repeat_key(enter.clone());
        runtime.frame(f64::from(step) / 60.0);
        assert!(runtime.find("actor-dossier").is_some());
    }
    assert_eq!(runtime.state.brain.detail_revision, revision + 1);
    assert_eq!(
        runtime.state.intents,
        vec![Intent::Dossier {
            actor_id: "first".into(),
        }]
    );

    runtime.key_up(enter.clone());
    runtime.key(enter.clone());
    runtime.frame(8.0 / 60.0);
    for step in 9..14 {
        runtime.repeat_key(enter.clone());
        runtime.frame(f64::from(step) / 60.0);
        assert!(runtime.find("actor-dossier").is_none());
    }
    assert_eq!(runtime.state.brain.detail_revision, revision + 2);
    assert_eq!(runtime.state.intents.len(), 1);
}
