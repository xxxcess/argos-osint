//! Compact readiness checks over the current registration's retained observations.

use fleetworks_contracts::context::Permission;
use fleetworks_contracts::readiness::ReadinessCheckId;
use rune::El;
use rune_kit::Kit;

use crate::app::State;
use crate::inbox_qa::AssistantHealth;
use crate::readiness_cards;
use crate::startup_checks;
use crate::theme::StatusTone;
use crate::views::quiet;

/// Reuse each mark while its visible status and accessible caption stay the same.
fn tick(id: &str, title: &'static str, caption: &'static str, tone: StatusTone) -> El {
    rune::memo(
        format!("today-check-{id}"),
        (title, caption, tone as u8),
        move || {
            let label = format!("{title} · {caption}");
            rune::el()
                .role("status")
                .label(label.clone())
                .help(label)
                .min_w(0.0)
                .grow(1.0)
                .h(7.0)
                .radius(3.0)
                .fill(tone.fg())
                .motion(rune::Spring::NONE)
        },
    )
}

pub(super) fn view(state: &State, kit: &Kit) -> Option<El> {
    if !state.permission(Permission::ReadBackend) {
        return None;
    }
    let mut marks = Vec::new();
    let mut ready = 0;
    if let Some(readiness) = startup_checks::scoped_readiness(state) {
        // The companion can return a different ordering on each refresh.
        for id in ReadinessCheckId::ALL {
            if id == ReadinessCheckId::ClassifierTraining {
                continue;
            }
            let Some(check) = readiness
                .checks
                .iter()
                .find(|check| check.id == id && state.readiness_check_applies(check))
            else {
                continue;
            };
            let (caption, tone) =
                readiness_cards::compact_check_status(check, state.readiness_check_fresh(check));
            ready += usize::from(tone == StatusTone::Ok);
            marks.push(tick(id.as_str(), readiness_cards::title(id), caption, tone));
        }
    }
    if let Some(assistant) = state.assistant_health() {
        ready += usize::from(assistant == AssistantHealth::Ready);
        marks.push(tick(
            "assistant",
            "Assistant",
            assistant.caption(),
            assistant.tone(),
        ));
    }
    if marks.is_empty() {
        return None;
    }

    let summary = format!("{ready} of {} checks ready", marks.len());
    Some(
        rune::row()
            .key("today-check-summary")
            .role("group")
            .label(summary.clone())
            .w_full()
            .min_w(0.0)
            .gap(12.0)
            .center_y()
            .child(
                rune::row()
                    .key("today-check-ticks")
                    .gap(4.0)
                    .grow(1.0)
                    .min_w(0.0)
                    .children(marks),
            )
            .child(quiet(summary, kit).w(126.0).wrap().a11y_hidden()),
    )
}

#[cfg(test)]
mod tests {
    use fleetworks_contracts::connect::RegistrationReceipt;
    use fleetworks_contracts::readiness::ReadinessCheck;
    use fleetworks_contracts::readiness::ReadinessState;
    use fleetworks_contracts::readiness::WorkstationReadiness;
    use rune::Cx;
    use rune::Env;
    use rune::Runtime;

    use super::view;
    use super::El;
    use super::ReadinessCheckId;
    use super::State;
    use super::StatusTone;

    fn summary(state: &State, _: &mut Cx<State>) -> El {
        rune::col()
            .w_full()
            .children(view(state, &crate::theme::kit()))
    }

    fn reply(
        state: &State,
        specs: &[(ReadinessCheckId, ReadinessState)],
        observed: &str,
    ) -> WorkstationReadiness {
        let context = state.registration.context.as_ref().unwrap();
        let checks = specs
            .iter()
            .map(|&(id, state)| {
                let mut check = ReadinessCheck::new(
                    id,
                    state,
                    "fixture".into(),
                    "Synthetic readiness".into(),
                    observed.to_owned(),
                );
                check.fresh_for_ms = 30_000;
                check
            })
            .collect();
        let mut readiness =
            WorkstationReadiness::new(context.deployment_id.clone(), observed.to_owned(), checks);
        readiness.registration = Some(RegistrationReceipt::new(
            context.deployment_id.clone(),
            context.workstation_id.clone(),
            context.registration_id.clone(),
            context.workstation_ip,
            context.registration_revision,
        ));
        readiness
    }

    #[test]
    fn refresh_retains_ticks_and_updates_only_the_changed_check() {
        let gateway = ReadinessCheckId::Gateway;
        let jobs = ReadinessCheckId::Jobs;
        let mut state = crate::tests::registered_fixture();
        let first = reply(
            &state,
            &[
                (jobs, ReadinessState::Ready),
                (gateway, ReadinessState::Ready),
            ],
            "2026-01-01T00:00:00Z",
        );
        state.complete_readiness(Ok(first));
        let mut rt = Runtime::new(state, summary, (400.0, 80.0), Env::new(true, 1.0));
        rt.set_system_reduced_motion(true);
        rt.frame(0.0);
        let mark = |rt: &Runtime<State>, key: &str| {
            rt.elements()
                .into_iter()
                .find(|element| element.key.as_deref() == Some(key) && !element.exiting)
                .expect("the previous mark stays mounted")
        };
        let gateway_key = "today-check-gateway";
        let jobs_key = "today-check-jobs";
        let gateway_initial = mark(&rt, gateway_key);
        let jobs_initial = mark(&rt, jobs_key);
        assert!(gateway_initial.rect[0] < jobs_initial.rect[0]);

        rt.update(|state, _| state.refresh_readiness());
        rt.frame(0.1);
        assert_eq!(mark(&rt, gateway_key).fill, gateway_initial.fill);
        assert_eq!(mark(&rt, jobs_key).label, jobs_initial.label);

        rt.update(|state, _| {
            let update = reply(
                state,
                &[
                    (gateway, ReadinessState::Ready),
                    (jobs, ReadinessState::Degraded),
                ],
                "2026-01-01T00:00:01Z",
            );
            state.complete_readiness(Ok(update));
        });
        rt.frame(0.1);
        let gateway_after = mark(&rt, gateway_key);
        let jobs_after = mark(&rt, jobs_key);
        assert_eq!(gateway_after.path, gateway_initial.path);
        assert_eq!(gateway_after.rect, gateway_initial.rect);
        assert_eq!(gateway_after.fill, gateway_initial.fill);
        assert_eq!(gateway_after.label, gateway_initial.label);
        assert_eq!(jobs_after.path, jobs_initial.path);
        assert_eq!(jobs_after.rect, jobs_initial.rect);
        assert_eq!(jobs_after.fill, StatusTone::Warn.fg());
        assert_eq!(jobs_after.label.as_deref(), Some("Jobs · Degraded"));

        rt.update(|state, _| state.complete_readiness(Err("Temporary outage".to_owned())));
        rt.frame(0.1);
        assert_eq!(
            mark(&rt, gateway_key).label.as_deref(),
            Some("Gateway · Stale")
        );
        assert_eq!(mark(&rt, jobs_key).label.as_deref(), Some("Jobs · Stale"));

        rt.update(|state, _| state.registration.context = None);
        rt.frame(0.1);
        assert!(rt.find("today-check-summary").is_none());
    }
}
