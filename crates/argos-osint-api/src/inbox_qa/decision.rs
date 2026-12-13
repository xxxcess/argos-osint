//! Evidence selection and publication constraints for Assistant planning.

use argos_osint_core::nlp::conversation::ClarificationReason;
use argos_osint_core::storage::inbox_qa::FrozenEvidence;
use argos_osint_core::storage::inbox_qa::PlanContext;
use argos_osint_core::storage::inbox_qa::ResponseMode;
use argos_osint_core::storage::inbox_qa::ResponsePlan;
use argos_osint_core::storage::inbox_qa::ResponseTask;
use fleetworks_contracts::chat::ChatSourceKind;
use fleetworks_contracts::chat::ChatSourceReference;
use fleetworks_contracts::chat::QaEvidenceProvenance;
use fleetworks_contracts::chat::QaNextRoute;
use fleetworks_contracts::chat::QaThreadScope;

use fleetworks_contracts::qa_calculation::calculate;
use fleetworks_contracts::qa_worker::verified_operational_sources;
use fleetworks_contracts::qa_worker::QaClarification;
use fleetworks_contracts::qa_worker::QaDialogueKind;
use fleetworks_contracts::qa_worker::QaWorkerPlan;
use fleetworks_contracts::readiness::ReadinessCheckId;

use super::analysis_evidence;
use super::question;
use super::question::ProductTopic;

pub(super) const COMPARE_JOB_ROUTE: &str = "compare-index-job";
pub(super) const INDEX_HISTORY_ROUTE: &str = "index-history";

/// Propose two distinct read paths from a verified operational reply.
#[must_use]
pub fn next_routes(
    evidence: &FrozenEvidence,
    reply: &str,
    history_available: bool,
    thread: Option<&QaThreadScope>,
) -> Option<[QaNextRoute; 2]> {
    if suppresses_suggestions(&evidence.request.question)
        || evidence.sources.iter().any(|source| {
            matches!(
                source.provenance,
                Some(QaEvidenceProvenance::Historical { .. })
            )
        })
    {
        return None;
    }
    let verified = verified_operational_sources(&evidence.request, reply)?;
    let cited = || {
        verified.iter().filter_map(|passage| {
            evidence.sources.iter().find(|source| {
                source.opaque_id == passage.source_id
                    && source.provenance == Some(QaEvidenceProvenance::Current)
            })
        })
    };
    match thread {
        Some(QaThreadScope::Source { source } | QaThreadScope::SourceInstance { source, .. }) => {
            let fact = cited().find(|fact| &fact.reference == source)?;
            return source_next_routes(source, &fact.label, &evidence.request.question);
        }
        Some(QaThreadScope::General) => {
            return general_next_routes(
                cited().map(|fact| fact.reference.kind),
                &evidence.request.question,
            );
        }
        Some(_) => return None,
        None => {}
    }
    let readiness = cited().find(|source| {
        source.reference.kind == ChatSourceKind::Readiness
            && source.reference.id == ReadinessCheckId::ActorSearch.as_str()
    })?;
    let refresh = QaNextRoute::new(
        "refresh-actor-search".into(),
        "Is actor search ready now?".into(),
        Some(readiness.reference.clone()),
    )
    .ok()?;
    let second =
        if let Some(job) = cited().find(|source| source.reference.kind == ChatSourceKind::Job) {
            QaNextRoute::new(
                COMPARE_JOB_ROUTE.into(),
                "What changed in the indexing job since the last check?".into(),
                Some(job.reference.clone()),
            )
        } else if history_available {
            QaNextRoute::new(
                INDEX_HISTORY_ROUTE.into(),
                "What changed in actor search indexing over the last hour?".into(),
                Some(readiness.reference.clone()),
            )
        } else {
            return None;
        }
        .ok()?;
    Some([refresh, second])
}

fn source_next_routes(
    source: &ChatSourceReference,
    label: &str,
    answered: &str,
) -> Option<[QaNextRoute; 2]> {
    let prompts = match source.kind {
        ChatSourceKind::Job
            if matches!(
                label,
                analysis_evidence::PUBLISHED | analysis_evidence::WITH_BREAKDOWN
            ) =>
        {
            let summary = ("product-summary", "What did this analysis find?");
            let coverage = ("product-coverage", "How many rows were checked?");
            let breakdown = ("product-breakdown", "Show the breakdown.");
            match question::product_topic(answered) {
                Some(ProductTopic::Coverage) if label == analysis_evidence::WITH_BREAKDOWN => {
                    [summary, breakdown]
                }
                Some(ProductTopic::Coverage) => [
                    summary,
                    ("job-status", "What is the current status of this job?"),
                ],
                Some(ProductTopic::Breakdown) => [summary, coverage],
                _ if label == analysis_evidence::WITH_BREAKDOWN => [breakdown, coverage],
                Some(ProductTopic::Summary) => [
                    coverage,
                    ("job-status", "What is the current status of this job?"),
                ],
                _ => [summary, coverage],
            }
        }
        ChatSourceKind::Job => [
            ("job-status", "What is the current status of this job?"),
            ("job-progress", "What percentage of this job is complete?"),
        ],
        ChatSourceKind::Readiness => [
            ("check-ready", "Is this readiness check ready now?"),
            (
                "check-reason",
                "Why is this readiness check in its current state?",
            ),
        ],
        _ => return None,
    };
    route_pair(prompts, Some(source))
}

fn general_next_routes(
    kinds: impl Iterator<Item = ChatSourceKind>,
    answered: &str,
) -> Option<[QaNextRoute; 2]> {
    let (mut metrics, mut jobs, mut readiness) = (false, false, false);
    for kind in kinds {
        metrics |= kind == ChatSourceKind::HostMetric;
        jobs |= matches!(kind, ChatSourceKind::Job | ChatSourceKind::JobCount);
        readiness |= kind == ChatSourceKind::Readiness;
    }
    let mut available = [
        (
            metrics,
            [
                ("workstation-resources", "What is our resource usage?"),
                ("workstation-memory", "How much memory is in use?"),
            ],
        ),
        (
            jobs,
            [
                ("workstation-running-jobs", "How many jobs are running?"),
                (
                    "workstation-queued-jobs",
                    "How many jobs are queued on this workstation?",
                ),
            ],
        ),
        (
            readiness,
            [
                (
                    "workstation-unresolved-checks",
                    "Which status checks are unresolved?",
                ),
                (
                    "workstation-ready-checks",
                    "Which status checks have passed?",
                ),
            ],
        ),
    ]
    .into_iter()
    .filter_map(|(matched, pair)| matched.then_some(pair));
    let groups: Vec<_> = available.by_ref().collect();
    let mut ranked = groups
        .iter()
        .map(|pair| pair[0])
        .chain(groups.iter().map(|pair| pair[1]))
        .filter(|(_, prompt)| !prompt.eq_ignore_ascii_case(answered.trim()));
    route_pair([ranked.next()?, ranked.next()?], None)
}

fn route_pair(
    [first, second]: [(&str, &str); 2],
    source: Option<&ChatSourceReference>,
) -> Option<[QaNextRoute; 2]> {
    let route = |(id, prompt): (&str, &str)| {
        QaNextRoute::new(id.into(), prompt.into(), source.cloned()).ok()
    };
    Some([route(first)?, route(second)?])
}

fn suppresses_suggestions(question: &str) -> bool {
    let normalized = question
        .to_ascii_lowercase()
        .replace('’', "'")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let normalized = normalized.trim_end_matches(['?', '!', '.']);
    normalized.ends_with("no suggestions")
        || normalized.ends_with("without suggestions")
        || normalized.ends_with("don't suggest anything")
}

/// Select from the frozen server-owned facts. The rules plan covers every mode.
#[must_use]
pub fn response_plan(evidence: &FrozenEvidence, context: &PlanContext) -> ResponsePlan {
    let dialogue_kind = evidence
        .request
        .dialogue
        .as_ref()
        .map(|dialogue| dialogue.kind);
    let operational = dialogue_kind == Some(QaDialogueKind::Operational);
    let contextual = dialogue_kind == Some(QaDialogueKind::Contextual);
    let clarify = dialogue_kind == Some(QaDialogueKind::Clarification);
    let historical = context.history_requested;
    let recheck = evidence
        .sources
        .iter()
        .any(|source| source.provenance == Some(QaEvidenceProvenance::PreviousObservation));
    let mode = if clarify {
        ResponseMode::Clarification
    } else if historical {
        ResponseMode::Historical
    } else if recheck {
        ResponseMode::Recheck
    } else if operational || contextual {
        ResponseMode::Current
    } else {
        ResponseMode::Conversation
    };
    let guidance = context.guidance.filter(|guidance| {
        let words = evidence
            .request
            .passages
            .iter()
            .take(3)
            .map(|p| p.text.split_whitespace().count())
            .sum::<usize>();
        operational
            && !suppresses_suggestions(&evidence.request.question)
            && words + guidance.text().split_whitespace().count()
                <= fleetworks_contracts::chat::QA_MAX_WORDS
            && context
                .focus
                .as_ref()
                .is_none_or(|focus| focus.allows_suggestions())
    });
    let calculation = if dialogue_kind == Some(QaDialogueKind::General)
        && context.inbox_notifications.is_none()
    {
        calculate(&evidence.request.question)
    } else {
        None
    };
    let note = calculation
        .map(|calculation| calculation.equation())
        .unwrap_or_else(|| match (mode, guidance.is_some()) {
        _ if contextual => "Explain the general part of the question.",
        (ResponseMode::Historical, true) => {
            "Explain the recorded observations and offer the approved check."
        }
        (ResponseMode::Historical, false) => {
            "Explain the recorded observations within their stated coverage."
        }
        (ResponseMode::Recheck, true) => {
            "Compare the earlier and current observations, then offer the approved check."
        }
        (ResponseMode::Recheck, false) => "Compare the earlier and current observations in order.",
        (ResponseMode::Current, true) => {
            "Explain the current observation and offer the approved check."
        }
        (ResponseMode::Current, false) => {
            "Answer using the most relevant verified current observations."
        }
        (ResponseMode::Clarification, _) if historical => {
            "Explain that the requested local history is unavailable."
        }
        (ResponseMode::Clarification, _) => "Ask for the missing focus before answering.",
        (ResponseMode::Conversation, _) => match dialogue_kind {
            Some(QaDialogueKind::Greeting) => "Greet the operator briefly.",
            Some(QaDialogueKind::Acknowledgement) => "Acknowledge the operator briefly.",
            Some(QaDialogueKind::Help) => "Describe general questions and the workstation observations you can help interpret.",
            Some(QaDialogueKind::Recall) => "Answer from the authorized earlier exchanges.",
            Some(QaDialogueKind::General) if context.inbox_notifications.is_some() => {
                "Use the client-reported summary for this Inbox. Its notification counts describe the client view."
            }
            Some(QaDialogueKind::General) => "Answer the question using your knowledge.",
            _ => "Respond briefly to the current conversational request.",
        },
    }
    .to_owned());
    let ordered_passages = evidence
        .request
        .passages
        .iter()
        .take(3)
        .map(|passage| passage.source_id.clone())
        .collect::<Vec<_>>();
    let required = if contextual
        || recheck
        || historical
        || evidence.sources.iter().any(|source| !source.whole_passage)
    {
        evidence
            .request
            .passages
            .iter()
            .take(ordered_passages.len())
            .take_while(|passage| !passage.job_log_tail)
            .count()
    } else {
        usize::from(operational)
    };
    let focus = context.worker_focus();
    let constrained = context
        .focus
        .as_ref()
        .is_some_and(|focus| !focus.constraints.is_empty());
    let needs_time_clarification = clarify
        && context.pending.as_ref().is_some_and(|pending| {
            pending.reason == ClarificationReason::Time || pending.temporal.is_some()
        });
    let clarification = clarify.then(|| {
        if historical {
            QaClarification::HistoryUnavailable
        } else {
            match context.pending.as_ref().map(|pending| pending.reason) {
                Some(ClarificationReason::Time) => QaClarification::Time,
                _ => QaClarification::Subject,
            }
        }
    });
    let worker = dialogue_kind.map(|_| {
        let mut worker = QaWorkerPlan::new(
            focus,
            note.clone(),
            ordered_passages[..required].to_vec(),
            guidance,
        );
        worker.clarification = clarification;
        worker
    });
    ResponsePlan {
        task: ResponseTask::ResponsePlan,
        version: 1,
        snapshot: evidence.binding().unwrap_or_default(),
        decision_generation: context.decision_generation,
        mode,
        focus: context.focus.clone(),
        clarification: context.pending.clone(),
        ordered_passages,
        worker,
        requires_worker_support: historical
            || needs_time_clarification
            || operational && constrained
            || matches!(
                dialogue_kind,
                Some(QaDialogueKind::General | QaDialogueKind::Contextual)
            ),
        negotiated: false,
        thinking: None,
        note,
    }
}

#[cfg(test)]
mod tests {
    use argos_osint_core::nlp::conversation::PendingClarification;
    use argos_osint_core::storage::inbox_qa::Source;
    use fleetworks_contracts::chat::ChatSourceKind;
    use fleetworks_contracts::chat::ChatSourceReference;
    use fleetworks_contracts::chat::QaDecisionPreference;
    use fleetworks_contracts::qa_worker::QaPassage;
    use fleetworks_contracts::qa_worker::QaWorkerDialogue;
    use fleetworks_contracts::qa_worker::QaWorkerRequest;

    use super::*;

    #[test]
    fn job_explanation_keeps_current_status_required_and_recent_logs_optional() {
        let reference = ChatSourceReference::new(ChatSourceKind::Job, "test-job".into()).unwrap();
        let status = QaPassage::new("status".into(), "Selected job is running.".into());
        let mut log = QaPassage::new("log".into(), "Recent job log (info): Working.".into());
        log.job_log_tail = true;
        let mut request = QaWorkerRequest::new(
            "turn".into(),
            "snapshot".into(),
            "What happened with this job?".into(),
            vec![status, log],
        );
        request.dialogue = Some(QaWorkerDialogue {
            kind: QaDialogueKind::Operational,
            history: Vec::new(),
        });
        let status_source = Source {
            opaque_id: "status".into(),
            reference,
            label: "Selected job".into(),
            observed_at: "2026-11-27T00:00:00Z".into(),
            provenance: Some(QaEvidenceProvenance::Current),
            measurement: None,
            whole_passage: false,
        };
        let log_source = Source {
            opaque_id: "log".into(),
            label: "Recent job log".into(),
            whole_passage: true,
            ..status_source.clone()
        };
        let evidence = FrozenEvidence {
            request,
            sources: vec![status_source, log_source],
            sampled_at_ms: 1,
        };
        let context = PlanContext {
            focus: None,
            pending: None,
            guidance: None,
            history_requested: false,
            inbox_notifications: None,
            decision_preference: QaDecisionPreference::RulesOnly,
            decision_generation: 1,
        };
        let mut plan = response_plan(&evidence, &context);
        assert_eq!(plan.ordered_passages, ["status", "log"]);
        assert_eq!(plan.worker.as_ref().unwrap().required_passages, ["status"]);
        let legacy = plan.request(&evidence).unwrap();
        assert_eq!(legacy.passages.len(), 1);
        assert!(legacy.plan.is_none());
        plan.negotiated = true;
        assert!(plan.request(&evidence).unwrap().passages[1].job_log_tail);
    }

    #[test]
    fn standalone_arithmetic_freezes_the_equation_for_thinking() {
        let mut evidence = FrozenEvidence {
            request: QaWorkerRequest::new(
                "turn".into(),
                "snapshot".into(),
                "what is 5 * 5?".into(),
                Vec::new(),
            ),
            sources: Vec::new(),
            sampled_at_ms: 1,
        };
        evidence.request.dialogue = Some(QaWorkerDialogue {
            kind: QaDialogueKind::General,
            history: Vec::new(),
        });
        let context = PlanContext {
            focus: None,
            pending: None,
            guidance: None,
            history_requested: false,
            inbox_notifications: None,
            decision_preference: QaDecisionPreference::RulesOnly,
            decision_generation: 1,
        };
        let mut plan = response_plan(&evidence, &context);
        plan.negotiated = true;
        let request = plan.request(&evidence).unwrap();
        assert_eq!(request.plan.unwrap().note, "5 * 5 = 25.");
        assert!(plan.requires_worker_support);
        assert!(plan.ordered_passages.is_empty());

        evidence.request.question = "Who is Einstein?".into();
        assert_eq!(
            response_plan(&evidence, &context).note,
            "Answer the question using your knowledge."
        );
    }

    #[test]
    fn ambiguous_time_requires_a_worker_that_understands_time_clarification() {
        let mut request = QaWorkerRequest::new(
            "turn".into(),
            "snapshot".into(),
            "What happened recently?".into(),
            Vec::new(),
        );
        request.dialogue = Some(QaWorkerDialogue {
            kind: QaDialogueKind::Clarification,
            history: Vec::new(),
        });
        let evidence = FrozenEvidence {
            request,
            sources: Vec::new(),
            sampled_at_ms: 1,
        };
        let mut context = PlanContext {
            focus: None,
            pending: Some(PendingClarification {
                reason: ClarificationReason::Time,
                choices: Vec::new(),
                temporal: None,
            }),
            guidance: None,
            history_requested: false,
            inbox_notifications: None,
            decision_preference: QaDecisionPreference::RulesOnly,
            decision_generation: 1,
        };
        let plan = response_plan(&evidence, &context);
        assert!(plan.requires_worker_support);
        assert_eq!(
            plan.worker.unwrap().clarification,
            Some(QaClarification::Time)
        );

        context.pending.as_mut().unwrap().reason = ClarificationReason::Subject;
        let plan = response_plan(&evidence, &context);
        assert!(!plan.requires_worker_support);
        assert_eq!(
            plan.worker.unwrap().clarification,
            Some(QaClarification::Subject)
        );
    }

    #[test]
    fn only_a_grounded_diagnosis_can_offer_the_readiness_and_index_job_routes() {
        let readiness =
            "Actor search is not ready. The cause of search unavailability remains unconfirmed.";
        let job = "Actor indexing job is failed. The job log recorded worker memory exhaustion.";
        let source = |opaque: &str, kind, id: &str| Source {
            opaque_id: opaque.into(),
            reference: ChatSourceReference::new(kind, id.into()).unwrap(),
            label: id.into(),
            observed_at: "2026-11-28T15:00:00Z".into(),
            provenance: Some(QaEvidenceProvenance::Current),
            measurement: None,
            whole_passage: false,
        };
        let mut evidence = FrozenEvidence {
            request: QaWorkerRequest::new(
                "turn".into(),
                "snapshot".into(),
                "Why isn't actor search ready?".into(),
                vec![
                    QaPassage::new("status".into(), readiness.into()),
                    QaPassage::new("job".into(), job.into()),
                ],
            ),
            sources: vec![
                source("status", ChatSourceKind::Readiness, "actor_search"),
                source("job", ChatSourceKind::Job, "job-42"),
            ],
            sampled_at_ms: 1,
        };
        let reply = format!("{readiness} {job}");
        let [refresh, compare] = next_routes(&evidence, &reply, true, None).unwrap();
        assert_eq!(refresh.prompt, "Is actor search ready now?");
        assert_eq!(compare.id, COMPARE_JOB_ROUTE);
        assert_eq!(compare.source.unwrap().id, "job-42");
        assert!(next_routes(&evidence, readiness, false, None).is_none());
        assert_eq!(
            next_routes(&evidence, readiness, true, None).unwrap()[1].id,
            INDEX_HISTORY_ROUTE
        );
        assert!(next_routes(
            &evidence,
            "Search is unavailable because the worker ran out of memory.",
            true,
            None,
        )
        .is_none());
        let selected = evidence.sources[1].reference.clone();
        let job_thread = QaThreadScope::Source {
            source: selected.clone(),
        };
        let job_routes = next_routes(&evidence, job, false, Some(&job_thread)).unwrap();
        assert!(job_routes
            .iter()
            .all(|route| route.source.as_ref() == Some(&selected)));
        assert_ne!(job_routes[0].prompt, job_routes[1].prompt);
        assert!(next_routes(&evidence, readiness, true, Some(&job_thread)).is_none());

        let general = next_routes(&evidence, &reply, false, Some(&QaThreadScope::General)).unwrap();
        assert!(general.iter().all(|route| route.source.is_none()));
        assert_ne!(general[0].prompt, general[1].prompt);
        evidence.request.question.push_str(" No suggestions.");
        assert!(next_routes(&evidence, &reply, true, None).is_none());
        assert!(next_routes(&evidence, job, false, Some(&job_thread)).is_none());
    }

    #[test]
    fn publication_routes_keep_the_selected_job_and_narrow_the_next_read() {
        let selected = ChatSourceReference::new(ChatSourceKind::Job, "product-42".into()).unwrap();
        let job_thread = QaThreadScope::Source {
            source: selected.clone(),
        };
        let job = "Dataset publication with breakdown is completed.";
        let mut evidence = FrozenEvidence {
            request: QaWorkerRequest::new(
                "turn".into(),
                "snapshot".into(),
                "What did this analysis find?".into(),
                vec![QaPassage::new("job".into(), job.into())],
            ),
            sources: vec![Source {
                opaque_id: "job".into(),
                reference: selected.clone(),
                label: analysis_evidence::WITH_BREAKDOWN.into(),
                observed_at: "2026-11-28T15:00:00Z".into(),
                provenance: Some(QaEvidenceProvenance::Current),
                measurement: None,
                whole_passage: false,
            }],
            sampled_at_ms: 1,
        };
        let [breakdown, coverage] = next_routes(&evidence, job, false, Some(&job_thread)).unwrap();
        assert_eq!(breakdown.source.as_ref(), Some(&selected));
        assert_eq!(coverage.source.as_ref(), Some(&selected));
        assert_eq!(
            question::product_topic(&breakdown.prompt),
            Some(ProductTopic::Breakdown)
        );
        assert_eq!(
            question::product_topic(&coverage.prompt),
            Some(ProductTopic::Coverage)
        );
        evidence.request.question = breakdown.prompt;
        assert_eq!(
            next_routes(&evidence, job, false, Some(&job_thread)).unwrap()[0].id,
            "product-summary"
        );
    }
}
