use argos_osint_core::storage::inbox_qa::HealthFact;
use argos_osint_core::storage::inbox_qa::StatusCheckTally;
use fleetworks_contracts::chat::QA_MAX_FINDINGS;
use fleetworks_contracts::chat::QA_MAX_WORDS;
use fleetworks_contracts::qa_worker::exact_span;
use fleetworks_contracts::qa_worker::QaGuidance;
use fleetworks_contracts::readiness::ReadinessCheckId;
use fleetworks_contracts::readiness::ReadinessState;

use super::question::StatusChecks;

/// Project a verified caller registration without including private registration data.
pub(super) fn verified_registration() -> HealthFact {
    HealthFact {
        id: ReadinessCheckId::Registration.as_str().into(),
        label: "Registration".into(),
        status: ReadinessState::Ready.as_str().into(),
        reason: Some("The workstation registration was verified for this request.".into()),
        explanation: String::new(),
    }
}

pub(super) fn label(fact: &HealthFact) -> &str {
    crate::workstation::qa_readiness_label(&fact.id).unwrap_or(&fact.label)
}

pub(super) fn answer(fact: &HealthFact) -> String {
    let label = label(fact);
    let status = match fact.status.as_str() {
        "ready" => "is ready",
        "failed" | "not ready" | "not_ready" => "is not ready",
        "unavailable" => "readiness could not be verified",
        "not applicable" | "not_applicable" => "readiness is not applicable",
        "degraded" => "is degraded",
        "running" if fact.id == "classifier_training" => "has unfinished resource work",
        "running" => "work is in progress",
        _ => "readiness is unknown",
    };
    let mut answer = format!("{label} {status}.");
    if let Some(reason) = fact.reason.as_deref().filter(|reason| {
        !reason.is_empty()
            && answer.split_whitespace().count() + reason.split_whitespace().count()
                <= QA_MAX_WORDS / QA_MAX_FINDINGS
    }) {
        answer.push(' ');
        answer.push_str(reason);
    }
    answer
}

pub(super) fn has_explanation(fact: &HealthFact) -> bool {
    fact.reason.is_some() || guidance(fact).is_some()
}

pub(super) fn diagnostic_answer(fact: &HealthFact) -> String {
    let mut answer = self::answer(fact);
    if fact.id == ReadinessCheckId::ActorSearch.as_str()
        && matches!(
            fact.status.as_str(),
            "not ready" | "not_ready" | "failed" | "running" | "degraded"
        )
    {
        answer.push_str(" The cause of search unavailability remains unconfirmed.");
    }
    answer
}

/// Only observed readiness states that can be compared across samples.
pub(super) fn comparison_state(fact: &HealthFact) -> Option<&'static str> {
    Some(match fact.status.as_str() {
        "ready" => "ready",
        "failed" | "not ready" | "not_ready" => "not ready",
        "degraded" => "degraded",
        "running" => "in progress",
        _ => return None,
    })
}

/// Project an allowlisted suggestion independently of its factual observation.
pub(super) fn guidance(fact: &HealthFact) -> Option<QaGuidance> {
    Some(match (fact.id.as_str(), fact.status.as_str()) {
        ("actor_catalog", "not ready" | "not_ready") => QaGuidance::ReviewActorCatalog,
        ("actor_search", "not ready" | "not_ready") => QaGuidance::ReviewActorSearch,
        ("actor_search", "running") => QaGuidance::CheckIndexProgress,
        ("classifier_inference", "unknown" | "unavailable") => {
            QaGuidance::ReviewClassifierInference
        }
        ("datastore", "unavailable") => QaGuidance::ReviewDatastore,
        _ => return None,
    })
}

#[derive(Clone, Copy)]
pub(super) struct StatusCheckFollowUp {
    pub hinted_count: Option<usize>,
    pub previous_tally: Option<StatusCheckTally>,
}

pub(super) struct StatusCheckReport<'a> {
    pub summary: String,
    pub details: Vec<&'a HealthFact>,
    pub tally: StatusCheckTally,
}

/// Read the aggregate sentence used by retained replies before typed tallies were stored.
pub(super) fn retained_status_check_tally(summary: &str) -> Option<StatusCheckTally> {
    let summary = summary.strip_prefix("The current status checks show ")?;
    let (passed, remainder) = summary.split_once(" passed, ")?;
    let (failed, unresolved) = remainder.split_once(" failed, and ")?;
    passed.parse::<usize>().ok()?;
    Some(StatusCheckTally {
        failed: failed.parse().ok()?,
        unresolved: unresolved.strip_suffix(" unresolved.")?.parse().ok()?,
    })
}

/// Summarize the same fresh status groups used by the Workstation view.
pub(super) fn status_check_summary<'a>(
    facts: impl Iterator<Item = &'a HealthFact>,
    selection: StatusChecks,
    follow_up: Option<StatusCheckFollowUp>,
) -> Option<StatusCheckReport<'a>> {
    let mut facts = facts.peekable();
    facts.peek()?;
    let (mut passed, mut failed, mut unresolved) = (Vec::new(), Vec::new(), Vec::new());
    for fact in facts.filter(|fact| {
        fact.id == ReadinessCheckId::Registration.as_str()
            || (fact.id != ReadinessCheckId::ClassifierTraining.as_str()
                && crate::workstation::qa_readiness_label(&fact.id).is_some())
    }) {
        match fact.status.as_str() {
            "not applicable" | "not_applicable" => {}
            "ready" => passed.push(fact),
            "failed" => failed.push(fact),
            _ => unresolved.push(fact),
        }
    }

    let tally = StatusCheckTally {
        failed: failed.len(),
        unresolved: unresolved.len(),
    };
    let corrected_count = follow_up
        .filter(|_| selection == StatusChecks::Failed)
        .and_then(|follow_up| {
            let previous = follow_up.previous_tally?;
            follow_up.hinted_count.filter(|count| {
                *count != 0 && *count == previous.unresolved && *count != previous.failed
            })
        });
    let selection = match (selection, follow_up, corrected_count) {
        (StatusChecks::Failed, _, Some(_)) => StatusChecks::Unresolved,
        (StatusChecks::All, Some(_), _) if failed.is_empty() && !unresolved.is_empty() => {
            StatusChecks::Unresolved
        }
        _ => selection,
    };

    let all_summary = if passed.is_empty() && failed.is_empty() && unresolved.is_empty() {
        "No status checks apply in the latest observation.".into()
    } else {
        format!(
            "The current status checks show {} passed, {} failed, and {} unresolved.",
            passed.len(),
            tally.failed,
            tally.unresolved,
        )
    };
    let (group, mut details) = match selection {
        StatusChecks::All => (None, failed.into_iter().chain(unresolved).collect()),
        StatusChecks::Passed => (Some("passed"), passed),
        StatusChecks::NotPassed => (
            Some("not passed"),
            failed.into_iter().chain(unresolved).collect(),
        ),
        StatusChecks::Failed => (Some("failed"), failed),
        StatusChecks::Unresolved => (Some("unresolved"), unresolved),
    };
    details.sort_by_key(|fact| priority(fact));
    let mut summary = match (group, details.as_slice()) {
        (None, _) => all_summary,
        (Some("not passed"), []) => "No non-passing status checks were observed.".into(),
        (Some("not passed"), [fact]) => {
            format!("One status check has not passed: {}.", label(fact))
        }
        (Some("not passed"), _) => {
            let names = details.iter().map(|fact| label(fact)).collect::<Vec<_>>();
            format!(
                "{} status checks have not passed: {}.",
                names.len(),
                names.join(", ")
            )
        }
        (Some(group), []) => format!("No {group} status checks were observed."),
        (Some(group), [fact]) => format!("One {group} status check covers {}.", label(fact)),
        (Some(group), _) => {
            let names = details.iter().map(|fact| label(fact)).collect::<Vec<_>>();
            format!(
                "{} {group} status checks cover {}.",
                names.len(),
                names.join(", ")
            )
        }
    };
    if let Some(count) = corrected_count {
        summary = format!(
            "The earlier count of {count} was for unresolved checks. The latest check found {} failed and {} unresolved. {summary}",
            tally.failed, tally.unresolved,
        );
    }
    Some(StatusCheckReport {
        summary,
        details,
        tally,
    })
}

/// Show current blockers and in-progress work before passed checks in a broad summary.
pub(super) fn priority(fact: &HealthFact) -> u8 {
    match fact.status.as_str() {
        "failed" => 0,
        "not ready" | "not_ready" | "degraded" => 1,
        "unavailable" => 2,
        "running" => 3,
        "ready" => 5,
        _ => 4,
    }
}

/// A mixed overview preserves both the first observed blocker and a passed check.
pub(super) fn mixed_summary_facts(facts: &[HealthFact]) -> Option<[&HealthFact; 2]> {
    let blocker = facts
        .iter()
        .filter(|fact| priority(fact) <= 2)
        .min_by_key(|fact| (priority(fact), guidance(fact).is_none()))?;
    let passed = facts.iter().find(|fact| fact.status == "ready")?;
    Some([blocker, passed])
}

/// Promote a model-selected readiness subject, state, or reason to its complete
/// authorized observation. A partial name, description fragment, or negated
/// status word alone cannot select an observation.
pub fn validated_summary_finding<'a>(
    passage: &'a str,
    label: &str,
    start: u32,
    end: u32,
    text: &str,
) -> Option<&'a str> {
    if label.is_empty() || !exact_span(passage, start, end, text) {
        return None;
    }
    let (state, reason) = passage
        .split_once(". ")
        .map_or((passage.strip_suffix('.')?, None), |(state, reason)| {
            (state, reason.strip_suffix('.'))
        });
    let status = state.strip_prefix(label)?.strip_prefix(' ')?;
    let status = status
        .strip_prefix("readiness is ")
        .or_else(|| status.strip_prefix("is "))
        .unwrap_or(status);
    let state_end = state.chars().count();
    let covers = |lo, hi| (start as usize) <= lo && (end as usize) >= hi;
    let selected = covers(0, label.chars().count())
        || covers(state_end - status.chars().count(), state_end)
        || reason
            .is_some_and(|reason| covers(state_end + 2, state_end + 2 + reason.chars().count()));
    selected.then_some(passage)
}

#[cfg(test)]
mod tests {
    use super::answer;
    use super::guidance;
    use super::mixed_summary_facts;
    use super::retained_status_check_tally;
    use super::status_check_summary;
    use super::validated_summary_finding;
    use super::verified_registration;
    use super::StatusCheckFollowUp;
    use super::StatusChecks;
    use argos_osint_core::storage::inbox_qa::HealthFact;
    use fleetworks_contracts::qa_worker::QaGuidance;

    fn fact(id: &str, status: &str, reason: Option<&str>) -> HealthFact {
        HealthFact {
            id: id.into(),
            label: "Old cached label".into(),
            status: status.into(),
            explanation: "This old generic statement is irrelevant to the result.".into(),
            reason: reason.map(str::to_owned),
        }
    }

    #[test]
    fn mixed_overview_keeps_a_passed_check_and_an_observed_blocker() {
        let facts = [
            fact("gateway", "ready", None),
            fact("nlp", "unknown", None),
            fact("actor_catalog", "not ready", None),
        ];
        let [blocker, passed] = mixed_summary_facts(&facts).expect("mixed readiness");
        assert_eq!(blocker.id, "actor_catalog");
        assert_eq!(passed.id, "gateway");
        assert!(mixed_summary_facts(&facts[..2]).is_none());
        assert!(mixed_summary_facts(&facts[1..]).is_none());
    }

    #[test]
    fn direct_answers_preserve_probe_uncertainty_and_scope() {
        for (status, expected) in [
            ("ready", "Gateway is ready."),
            ("not ready", "Gateway is not ready."),
            ("unavailable", "Gateway readiness could not be verified."),
            ("not_applicable", "Gateway readiness is not applicable."),
            ("unknown", "Gateway readiness is unknown."),
        ] {
            assert_eq!(answer(&fact("gateway", status, None)), expected);
        }
        assert_eq!(
            answer(&fact(
                "actor_catalog",
                "not ready",
                Some("No completed seed was verified, and existing records may remain."),
            )),
            "Actor catalog is not ready. No completed seed was verified, and existing records may remain.",
        );
        assert_eq!(
            answer(&fact("classifier", "ready", None)),
            "Classifier service is ready.",
        );
        assert_eq!(
            answer(&fact("classifier_inference", "unknown", None)),
            "Atlas Rust-BERT inference readiness is unknown.",
        );
        assert_eq!(
            answer(&fact("classifier_training", "running", None)),
            "Legacy Natural training has unfinished resource work.",
        );
    }

    #[test]
    fn explanations_pair_current_observations_with_verified_actions() {
        let failed = fact(
            "actor_search",
            "not ready",
            Some("No serving index was observed."),
        );
        let passed = fact("actor_search", "ready", None);
        assert_eq!(guidance(&failed), Some(QaGuidance::ReviewActorSearch));
        assert_eq!(answer(&passed), "Actor search is ready.");
        assert_eq!(guidance(&passed), None);
    }

    #[test]
    fn unresolved_checks_exclude_passed_failed_and_retired_checks() {
        let facts = [
            fact("gateway", "ready", None),
            fact("jobs", "failed", None),
            fact(
                "actor_search",
                "running",
                Some("Index visibility is incomplete."),
            ),
            fact("actor_catalog", "not ready", None),
            fact("classifier_inference", "not applicable", None),
            fact("classifier_training", "not ready", None),
        ];
        let report = status_check_summary(facts.iter(), StatusChecks::Unresolved, None).unwrap();
        assert_eq!(
            report.summary,
            "2 unresolved status checks cover Actor catalog, Actor search."
        );
        assert_eq!(
            report
                .details
                .iter()
                .map(|fact| fact.id.as_str())
                .collect::<Vec<_>>(),
            ["actor_catalog", "actor_search"]
        );
        let report = status_check_summary(facts.iter(), StatusChecks::Failed, None).unwrap();
        assert_eq!(
            report.summary,
            "One failed status check covers Jobs service."
        );
        assert_eq!(report.details.len(), 1);
        let report =
            status_check_summary(facts[..2].iter(), StatusChecks::Unresolved, None).unwrap();
        assert_eq!(report.summary, "No unresolved status checks were observed.");
        let report = status_check_summary(facts.iter(), StatusChecks::NotPassed, None).unwrap();
        assert_eq!(
            report.summary,
            "3 status checks have not passed: Jobs service, Actor catalog, Actor search."
        );
        assert_eq!(
            report
                .details
                .iter()
                .map(|fact| fact.id.as_str())
                .collect::<Vec<_>>(),
            ["jobs", "actor_catalog", "actor_search"]
        );
        let registration = verified_registration();
        let report = status_check_summary(
            facts.iter().chain([&registration]),
            StatusChecks::Passed,
            None,
        )
        .unwrap();
        assert_eq!(
            report.summary,
            "2 passed status checks cover Gateway, Registration."
        );
        assert_eq!(report.details.len(), 2);
    }

    #[test]
    fn status_follow_up_clarifies_the_retained_tally_using_fresh_checks() {
        let previous = retained_status_check_tally(
            "The current status checks show 4 passed, 0 failed, and 7 unresolved.",
        )
        .unwrap();
        let facts = [
            fact("gateway", "ready", None),
            fact("jobs", "failed", None),
            fact("actor_catalog", "not ready", None),
        ];
        let report = status_check_summary(
            facts.iter(),
            StatusChecks::Failed,
            Some(StatusCheckFollowUp {
                hinted_count: Some(7),
                previous_tally: Some(previous),
            }),
        )
        .unwrap();
        assert_eq!(
            report.summary,
            "The earlier count of 7 was for unresolved checks. The latest check found 1 failed and 1 unresolved. One unresolved status check covers Actor catalog."
        );
        assert_eq!(report.details.len(), 1);
        assert_eq!(report.details[0].id, "actor_catalog");

        let report = status_check_summary(
            facts.iter(),
            StatusChecks::Failed,
            Some(StatusCheckFollowUp {
                hinted_count: Some(8),
                previous_tally: Some(previous),
            }),
        )
        .unwrap();
        assert_eq!(
            report.summary,
            "One failed status check covers Jobs service."
        );

        let all_known_checks = [
            "gateway",
            "datastore",
            "jobs",
            "brain",
            "control",
            "nlp",
            "classifier",
            "actor_catalog",
            "actor_search",
            "classifier_inference",
            "registration",
        ]
        .map(|id| fact(id, "unavailable", None));
        let report = status_check_summary(
            all_known_checks.iter(),
            StatusChecks::Failed,
            Some(StatusCheckFollowUp {
                hinted_count: Some(7),
                previous_tally: Some(previous),
            }),
        )
        .unwrap();
        assert_eq!(report.details.len(), all_known_checks.len());
        assert!(
            report.summary.split_whitespace().count() <= super::QA_MAX_WORDS,
            "Correction and all known check names fit the finding budget",
        );
    }

    fn selected<'a>(passage: &'a str, label: &str, text: &str) -> Option<&'a str> {
        let index = passage.find(text).expect("test extract occurs in passage");
        let start = passage[..index].chars().count() as u32;
        validated_summary_finding(
            passage,
            label,
            start,
            start + text.chars().count() as u32,
            text,
        )
    }

    #[test]
    fn model_may_select_a_full_subject_state_or_reason_for_a_summary() {
        let passage = "Actor catalog is not ready. No finished seed was verified.";
        for selection in [
            "Actor catalog",
            "not ready",
            "No finished seed was verified",
        ] {
            assert_eq!(selected(passage, "Actor catalog", selection), Some(passage));
        }
        for selection in ["catalog", "ready", "seed was verified"] {
            assert_eq!(selected(passage, "Actor catalog", selection), None);
        }
        assert_eq!(
            validated_summary_finding(passage, "Actor catalog", 1, 14, "Actor catalog"),
            None
        );
        assert_eq!(
            selected(
                "Atlas Rust-BERT inference readiness is unknown.",
                "Atlas Rust-BERT inference",
                "known",
            ),
            None,
        );
    }
}
