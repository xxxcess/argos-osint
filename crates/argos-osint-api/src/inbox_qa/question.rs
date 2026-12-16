pub(super) use argos_osint_core::nlp::conversation::CheckSelection as StatusChecks;
use argos_osint_core::nlp::conversation::Features;
use argos_osint_core::nlp::conversation::HintKind;
pub(super) use argos_osint_core::nlp::conversation::Metric;
use argos_osint_core::nlp::Span;
use fleetworks_contracts::chat::is_inbox_notification_question;
use fleetworks_contracts::chat::ChatSourceKind;
use fleetworks_contracts::chat::ChatSourceReference;
use fleetworks_contracts::readiness::ReadinessCheckId;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Question {
    Greeting,
    Acknowledgement,
    Help,
    FollowUp,
    ChooseSubject,
    Recall,
    ExplainSelected,
    Readiness(ReadinessCheckId),
    ReadinessExplanation(ReadinessCheckId),
    StatusChecks(StatusChecks),
    StatusChecksFollowUp(StatusChecks, Option<usize>),
    Metric(Metric),
    HostResources,
    JobsSummary,
    RunningJobList,
    JobProgress,
    ActiveJob(ActiveJobQuery),
    ContextStatus(ChatSourceKind),
    ContextLogs(ChatSourceKind),
    Configuration,
    Summary,
    Unsupported,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct ActiveJobQuery {
    pub read: ActiveJobRead,
    pub operation: Option<ActiveJobOperation>,
    pub state: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ActiveJobRead {
    Status,
    Progress,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ActiveJobOperation {
    SeedActors,
    IndexActors,
    TrainClassifier,
}

impl ActiveJobOperation {
    pub(super) fn matches(self, operation: &str) -> bool {
        match self {
            Self::SeedActors => matches!(operation, "actor_seed" | "seed_actors"),
            Self::IndexActors => matches!(operation, "actor_reindex" | "index_actor_catalog"),
            Self::TrainClassifier => operation == "classifier_train",
        }
    }
}

impl Question {
    pub(super) fn wants_measurement(self, metric: Metric) -> bool {
        match (self, metric) {
            (Self::Metric(requested), metric) => requested == metric,
            (Self::HostResources, Metric::Cpu | Metric::Memory | Metric::Disk)
            | (
                Self::JobsSummary,
                Metric::QueuedJobs | Metric::RunningJobs | Metric::RetryingJobs,
            ) => true,
            _ => false,
        }
    }
}

const GREETINGS: &[&str] = &[
    "hi there",
    "hello there",
    "hey there",
    "good morning",
    "good afternoon",
    "good evening",
    "hi",
    "hello",
    "hey",
];
const CURRENT_TIME: &[&str] = &[" right now", " currently", " at the moment", " now"];

pub(super) fn classify(question: &str) -> Question {
    classify_with_source(question, None)
}

/// Route an independent General turn to current workstation observations only.
pub(super) fn classify_general(question: &str) -> Question {
    if contextual_subject(question, None).is_some() {
        return Question::Unsupported;
    }
    let intent = classify(question);
    match intent {
        Question::Readiness(_)
        | Question::ReadinessExplanation(_)
        | Question::StatusChecks(_)
        | Question::Metric(_)
        | Question::HostResources
        | Question::JobsSummary
        | Question::RunningJobList
        | Question::Summary => intent,
        Question::Unsupported | Question::JobProgress | Question::ContextStatus(_) => {
            active_job_query(question).map_or(Question::Unsupported, Question::ActiveJob)
        }
        _ => Question::Unsupported,
    }
}

/// Only a question about the selected job may narrow a publication read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ProductTopic {
    Summary,
    Coverage,
    Change,
    Breakdown,
    Links,
    Leakage,
    Selection,
    Alternatives,
}

impl ProductTopic {
    pub(super) fn is_selection(self) -> bool {
        matches!(self, Self::Selection | Self::Alternatives)
    }
}

pub(super) fn product_topic(question: &str) -> Option<ProductTopic> {
    let normalized = normalized_question(question);
    let text = trim_sentence_end(&normalized);
    let text = text.strip_suffix(" no suggestions").map_or(text, |value| {
        value.trim_end_matches([' ', ',', '.', '?', ';'])
    });
    let text = without_closing_courtesy(without_opening_courtesy(text));
    match strip_any_suffix(text, CURRENT_TIME).unwrap_or(text) {
        "what did this analysis find"
        | "what did the analysis find"
        | "summarize this analysis"
        | "summarize this product"
        | "explain this product"
        | "what evidence supports this product" => Some(ProductTopic::Summary),
        "how many rows were checked"
        | "which rows were checked"
        | "which rows were checked for this finding"
        | "what rows were examined"
        | "how much of the dataset was analyzed"
        | "what was the coverage" => Some(ProductTopic::Coverage),
        "what changed overall"
        | "what drove the change"
        | "how much did the group mix contribute" => Some(ProductTopic::Change),
        "show the breakdown"
        | "what is the subgroup breakdown"
        | "which subgroup contributed most" => Some(ProductTopic::Breakdown),
        "are these links confirmed"
        | "are these the same person"
        | "do these records identify the same person"
        | "why were these records linked"
        | "what evidence supports this match" => Some(ProductTopic::Links),
        "is there target leakage"
        | "what was available after the cutoff"
        | "why was model evaluation blocked" => Some(ProductTopic::Leakage),
        "why was this lens selected"
        | "why was this lens chosen"
        | "why was this product selected"
        | "why was this product chosen"
        | "why did studio choose this lens"
        | "why did studio pick this lens"
        | "why this lens"
        | "how was this lens selected"
        | "how was this product selected"
        | "explain this studio selection" => Some(ProductTopic::Selection),
        "which alternatives were available"
        | "what alternatives were available"
        | "what alternatives were rejected"
        | "which alternatives were rejected"
        | "which candidates were rejected"
        | "why were the alternatives rejected"
        | "why was this lens chosen and what alternatives were rejected"
        | "what other lenses were considered"
        | "what other products were considered" => Some(ProductTopic::Alternatives),
        _ => None,
    }
}

pub(super) fn finding_topic(question: &str) -> Option<ProductTopic> {
    if let Some(topic) = product_topic(question) {
        return Some(topic);
    }
    let normalized = normalized_question(question);
    let text = without_closing_courtesy(without_opening_courtesy(trim_sentence_end(&normalized)));
    if matches!(
        text,
        "explain this finding"
            | "what evidence supports this finding"
            | "what did this finding show"
    ) {
        Some(ProductTopic::Summary)
    } else if text.starts_with("what caused ")
        || text.starts_with("why did ")
        || (text.starts_with("how did ") && text.ends_with(" change"))
    {
        Some(ProductTopic::Change)
    } else {
        None
    }
}

/// A selected anchor is the whole scope. A name or qualifier for a different
/// subject cannot redirect the request or turn it into an explanation of the anchor.
pub(super) fn classify_source(question: &str, source: &ChatSourceReference) -> Question {
    let normalized = normalized_question(question);
    let text = without_closing_courtesy(without_opening_courtesy(trim_sentence_end(&normalized)));
    let current = strip_any_suffix(text, CURRENT_TIME).unwrap_or(text);
    let words = terms(current);
    let intent = classify_with_source(question, Some(source.kind));
    match source.kind {
        ChatSourceKind::Job if product_topic(question).is_some() => Question::ExplainSelected,
        ChatSourceKind::Job
            if !includes(&words, &["cycle", "readiness", "indexing"])
                && !words.windows(2).any(|pair| {
                    matches!(
                        pair,
                        ["the" | "this" | "that" | "attached" | "selected", "check"]
                            | ["which" | "what", "job" | "task"]
                    )
                }) =>
        {
            match intent {
                Question::ExplainSelected
                | Question::JobProgress
                | Question::ContextStatus(ChatSourceKind::Job)
                | Question::ContextLogs(ChatSourceKind::Job) => intent,
                Question::Unsupported | Question::Greeting
                    if matches!(current, "how is it" | "how's it going" | "what about it") =>
                {
                    Question::ContextStatus(ChatSourceKind::Job)
                }
                _ => Question::Unsupported,
            }
        }
        ChatSourceKind::Readiness
            if matches!(
                current,
                "status"
                    | "status of this readiness check"
                    | "what is the status of this readiness check"
                    | "is this readiness check ready"
                    | "why is this readiness check in its current state"
                    | "is it ready"
            ) =>
        {
            Question::ExplainSelected
        }
        ChatSourceKind::Readiness => match intent {
            Question::Readiness(check) | Question::ReadinessExplanation(check)
                if source.id == check.as_str() =>
            {
                Question::ExplainSelected
            }
            Question::ExplainSelected | Question::FollowUp
                if !includes(&words, &["job", "task", "cycle", "indexing"]) =>
            {
                Question::ExplainSelected
            }
            _ => Question::Unsupported,
        },
        _ => Question::Unsupported,
    }
}

/// Recognize supported reads using an explicit or selected subject. Unrecognized
/// subjects and qualifiers stay outside the operational grammar.
pub(super) fn classify_with_source(question: &str, source: Option<ChatSourceKind>) -> Question {
    if source == Some(ChatSourceKind::Job)
        && product_topic(question).is_some_and(ProductTopic::is_selection)
    {
        return Question::ExplainSelected;
    }
    let normalized = normalized_question(question);
    let normalized = trim_sentence_end(&normalized);
    let normalized = normalized
        .strip_suffix(" no suggestions")
        .map_or(normalized, |question| {
            question.trim_end_matches([' ', ',', '.', '?', ';'])
        });
    let mut intent = classify_simple(normalized, source);
    if intent == Question::Unsupported {
        if let Some((first, second)) = normalized.split_once(" and ") {
            let first = classify_simple(
                trim_sentence_end(first.trim_end_matches([',', ' '])),
                source,
            );
            let second = classify_simple(trim_sentence_end(second), source);
            if first != second && is_operational(first) && is_operational(second) {
                intent = Question::ChooseSubject;
            }
        }
    }
    intent
}

pub(super) fn requests_comparison(question: &str) -> bool {
    let normalized = normalized_question(question);
    let request =
        without_closing_courtesy(without_opening_courtesy(trim_sentence_end(&normalized)));
    follow_up(request) == Some(FollowUp::Compare)
}

pub(super) fn asks_for_prior_reason(question: &str) -> bool {
    let normalized = normalized_question(question);
    let request =
        without_closing_courtesy(without_opening_courtesy(trim_sentence_end(&normalized)));
    follow_up(request) == Some(FollowUp::Reason)
}

/// Use the conversation worker's ordered terms after removing already-resolved
/// constraints or time. A tokenizer may omit punctuation but must not hide a
/// meaningful word from the scope checks in the intent grammar.
pub(super) fn parsed_text(question: &str, features: &Features, ignored: &[Span]) -> Option<String> {
    let mut parsed = String::with_capacity(question.len());
    let mut end = 0;
    for term in features.terms.as_ref()? {
        let gap = question.get(end..term.start_byte)?;
        if gap.chars().any(char::is_alphanumeric) {
            return None;
        }
        if !ignored
            .iter()
            .any(|span| span.start_byte < term.end_byte && term.start_byte < span.end_byte)
        {
            parsed.push_str(gap);
            parsed.push_str(term.slice(question)?);
        }
        end = term.end_byte;
    }
    let tail = question.get(end..)?;
    if tail.chars().any(char::is_alphanumeric) {
        return None;
    }
    parsed.push_str(tail);
    Some(parsed)
}

/// A parser can identify a question about a retained job's subject without
/// supplying either the job identity or permission to observe it.
pub(super) fn may_inherit_activity(
    question: &str,
    features: &Features,
    explicit_reference: bool,
) -> bool {
    let has_other_entity = features.hints.iter().any(|hint| {
        hint.kind == HintKind::Entity
            && !features.subjects.iter().any(|subject| {
                subject.start_byte <= hint.span.start_byte && subject.end_byte >= hint.span.end_byte
            })
    });
    if has_other_entity {
        return false;
    }
    let activity_subject = features.subjects.iter().any(|span| {
        span.slice(question).is_some_and(|name| {
            matches!(
                name.to_ascii_lowercase().as_str(),
                "job" | "task" | "cycle" | "notification"
            )
        })
    });
    let intent_word = features.hints.iter().any(|hint| {
        matches!(hint.kind, HintKind::Noun | HintKind::Verb)
            && hint.span.slice(question).is_some_and(|word| {
                let word = word.to_ascii_lowercase();
                STATUS_WORDS.contains(&word.as_str()) || PROGRESS_WORDS.contains(&word.as_str())
            })
    });
    activity_subject || explicit_reference && (intent_word || !features.question_words.is_empty())
}

fn normalized_question(question: &str) -> String {
    question
        .to_ascii_lowercase()
        .replace(['_', '-'], " ")
        .replace('’', "'")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn is_operational(intent: Question) -> bool {
    matches!(
        intent,
        Question::ExplainSelected
            | Question::Readiness(_)
            | Question::ReadinessExplanation(_)
            | Question::StatusChecks(_)
            | Question::Metric(_)
            | Question::HostResources
            | Question::JobsSummary
            | Question::RunningJobList
            | Question::JobProgress
            | Question::ActiveJob(_)
            | Question::ContextStatus(_)
            | Question::ContextLogs(_)
            | Question::Configuration
            | Question::Summary
    )
}

/// Keep explicit requests about local state on the evidence path even when
/// there is no supported observation for the particular question.
pub(super) fn refers_to_workstation(question: &str) -> bool {
    if is_inbox_notification_question(question) {
        return true;
    }
    let mut scoped = false;
    let mut operational_subject = false;
    let mut previous = "";
    let normalized = question.to_ascii_lowercase();
    for word in normalized.split(|ch: char| !ch.is_ascii_alphabetic()) {
        if word.is_empty() {
            continue;
        }
        if matches!(
            (previous, word),
            ("workstation", "status" | "configuration" | "logs")
                | ("embedded", "backend")
                | ("this" | "my" | "our", "workstation" | "backend" | "inbox")
        ) {
            return true;
        }
        scoped |= matches!(
            word,
            "my" | "our" | "this" | "these" | "current" | "recent" | "latest" | "here"
        );
        operational_subject |= matches!(
            word,
            "workstation"
                | "backend"
                | "notification"
                | "notifications"
                | "inbox"
                | "readiness"
                | "cpu"
                | "gpu"
                | "ram"
                | "memory"
                | "disk"
                | "processor"
                | "datastore"
                | "indexing"
        );
        previous = word;
    }
    scoped && operational_subject
}

const MIXED_SEPARATORS: &[&str] = &[
    "? ",
    ". ",
    "; ",
    ", and ",
    " and also ",
    " and ",
    " given ",
    " based on ",
];

/// Find a recognized workstation clause and an independent general question.
/// The renderer can still answer the workstation clause if the rest depends on local state.
pub(super) fn contextual_subject(
    question: &str,
    source: Option<ChatSourceKind>,
) -> Option<(Question, Option<&str>)> {
    let folded = question.to_ascii_lowercase();
    let mut grounded_only = None;
    for &separator in MIXED_SEPARATORS {
        for (offset, _) in folded.match_indices(separator) {
            let punctuation = usize::from(matches!(separator, "? " | ". "));
            let left = question[..offset + punctuation].trim();
            let right = question[offset + separator.len()..].trim();
            for (local, other) in [(left, right), (right, left)] {
                let local = classify_with_source(local, source);
                if is_operational(local) && classify(other) == Question::Unsupported {
                    if general_clause(other) {
                        return Some((local, Some(other)));
                    }
                    grounded_only.get_or_insert(local);
                }
            }
        }
    }
    grounded_only.map(|intent| (intent, None))
}

pub(super) fn general_clause(text: &str) -> bool {
    let folded = text.to_ascii_lowercase();
    let scoped = folded
        .split(|ch: char| !ch.is_ascii_alphabetic())
        .any(|word| {
            matches!(
                word,
                "my" | "our" | "your" | "this" | "these" | "those" | "here" | "it" | "its" | "them"
            )
        });
    let nested_workstation_clause = folded
        .split(['?', '.', ';'])
        .flat_map(|sentence| sentence.split(" and "))
        .flat_map(|clause| clause.split(" given "))
        .flat_map(|clause| clause.split(" based on "))
        .any(|clause| {
            let clause = clause.trim_matches([' ', ',']);
            is_operational(classify(clause.strip_prefix("also ").unwrap_or(clause)))
        });
    !scoped
        && !refers_to_workstation(text)
        && !nested_workstation_clause
        && matches!(
            folded.split_whitespace().next(),
            Some(
                "what"
                    | "what's"
                    | "why"
                    | "how"
                    | "how's"
                    | "when"
                    | "where"
                    | "who"
                    | "which"
                    | "is"
                    | "are"
                    | "can"
                    | "could"
                    | "would"
                    | "should"
                    | "does"
                    | "do"
                    | "explain"
                    | "describe"
                    | "define"
                    | "compare"
                    | "summarize"
                    | "tell"
            )
        )
}

fn classify_simple(question: &str, source: Option<ChatSourceKind>) -> Question {
    if GREETINGS.contains(&question) {
        return Question::Greeting;
    }
    let question = without_opening_courtesy(question);
    if let Some(intent) = conversational_intent(question, source) {
        return intent;
    }
    let question = without_closing_courtesy(question);
    if let Some(intent) = conversational_intent(question, source) {
        return intent;
    }
    let question = strip_any_suffix(question, CURRENT_TIME).unwrap_or(question);
    let request =
        strip_any_prefix(question, &["could you please ", "can you please "]).unwrap_or(question);
    let query = strip_article(
        strip_any_prefix(
            request,
            &[
                "what is ",
                "what's ",
                "what are ",
                "can you tell me ",
                "can you show me ",
                "can you check ",
                "could you tell me ",
                "could you show me ",
                "could you check ",
                "give me a ",
                "show me ",
                "tell me ",
                "show ",
                "check ",
            ],
        )
        .unwrap_or(request),
    );

    let current_query = strip_any_prefix(query, &["current ", "live "]).unwrap_or(query);
    if host_resources(current_query) {
        return Question::HostResources;
    }
    if jobs_summary(current_query) {
        return Question::JobsSummary;
    }
    if matches!(
        workstation_jobs_query(current_query),
        "what jobs are running"
            | "which jobs are running"
            | "what jobs are currently running"
            | "which jobs are currently running"
            | "running jobs"
            | "list running jobs"
            | "list current running jobs"
            | "list currently running jobs"
            | "jobs that are running"
    ) {
        return Question::RunningJobList;
    }
    if let Some(metric) = metric(current_query) {
        return Question::Metric(metric);
    }
    if let Some(checks) = status_checks(current_query) {
        return Question::StatusChecks(checks);
    }
    if let Some(intent) = status_checks_follow_up(current_query) {
        return intent;
    }
    if let Some(check) = readiness(question, query) {
        return Question::Readiness(check);
    }
    if let Some(check) = question
        .strip_prefix("why ")
        .and_then(|question| readiness(question, question))
    {
        return Question::ReadinessExplanation(check);
    }
    if query == "what happened with this readiness check" {
        return Question::ExplainSelected;
    }
    if let Some(intent) = selected_activity(request, source) {
        return intent;
    }
    if matches!(
        current_query,
        "workstation configuration"
            | "this workstation's configuration"
            | "backend mode"
            | "assistant configuration"
            | "which backend is this workstation using"
            | "which backend am i connected to"
            | "active assistant model"
            | "which assistant model is active"
            | "which model is the assistant using"
            | "is backend inference enabled"
            | "is backend inference on"
    ) {
        return Question::Configuration;
    }
    if summary(question, query) {
        return Question::Summary;
    }
    Question::Unsupported
}

fn conversational_intent(question: &str, source: Option<ChatSourceKind>) -> Option<Question> {
    if let Some(follow_up) = follow_up(question) {
        return Some(match source {
            Some(kind @ (ChatSourceKind::Job | ChatSourceKind::Cycle)) => match follow_up {
                FollowUp::Reason => Question::ExplainSelected,
                FollowUp::Refresh | FollowUp::Compare => Question::ContextStatus(kind),
            },
            _ => Question::FollowUp,
        });
    }
    if asks_to_recall(question) {
        return Some(Question::Recall);
    }
    let intent = match question {
        "how are you" | "how are you doing" | "how's it going" => Question::Greeting,
        "thanks" | "thank you" | "thanks a lot" | "thank you so much" | "many thanks" | "ok"
        | "okay" | "got it" | "understood" | "makes sense" | "great" => Question::Acknowledgement,
        "help"
        | "help me"
        | "can you help"
        | "could you help"
        | "i need help"
        | "help with setup"
        | "workstation help"
        | "how do i get started"
        | "how do i use this"
        | "how do i set up this workstation"
        | "how do i set up my workstation"
        | "what can you do"
        | "what can i ask"
        | "what can i ask you"
        | "what can i ask about"
        | "what should i ask"
        | "what can you help me with"
        | "what can you help with" => Question::Help,
        "what happened"
        | "what does this mean"
        | "what does this status mean"
        | "what is this"
        | "summarize this"
        | "can you summarize this"
        | "explain this"
        | "can you explain this"
        | "what is happening here"
        | "what's happening here"
        | "what is going on here"
        | "what's going on here"
        | "tell me about this" => Question::ExplainSelected,
        _ => return None,
    };
    Some(intent)
}

const REQUEST_WORDS: &[&str] = &[
    "a", "about", "am", "an", "and", "any", "are", "at", "be", "been", "being", "can", "could",
    "did", "do", "does", "for", "from", "get", "give", "had", "has", "have", "how", "how's", "i",
    "in", "is", "it", "it's", "its", "know", "let", "me", "my", "of", "on", "or", "our", "please",
    "report", "show", "some", "tell", "than", "that", "that's", "the", "there", "this", "to", "us",
    "was", "we", "were", "what", "what's", "whether", "which", "with", "would", "you", "your",
];
const PRESENT_WORDS: &[&str] = &[
    "already",
    "current",
    "currently",
    "latest",
    "live",
    "now",
    "right",
    "so",
    "still",
    "yet",
];
const WORKSTATION_WORDS: &[&str] = &["backend", "local", "workstation"];
const STATUS_WORDS: &[&str] = &[
    "active",
    "complete",
    "completed",
    "doing",
    "done",
    "failed",
    "finished",
    "going",
    "looking",
    "paused",
    "phase",
    "queued",
    "running",
    "stage",
    "started",
    "state",
    "status",
    "update",
    "waiting",
];
const PROGRESS_WORDS: &[&str] = &[
    "along",
    "far",
    "left",
    "many",
    "made",
    "much",
    "percent",
    "percentage",
    "processed",
    "progress",
    "records",
    "remaining",
    "remains",
    "rows",
    "total",
    "work",
];
const LOG_WORDS: &[&str] = &["error", "errors", "log", "logs", "warning", "warnings"];
const CAUSE_WORDS: &[&str] = &[
    "cause", "failure", "happened", "indicate", "mean", "reason", "why", "wrong",
];
const ACTIVITY_WORDS: &[&str] = &[
    "attached",
    "check",
    "cycle",
    "explain",
    "fail",
    "indexing",
    "job",
    "not",
    "notification",
    "recent",
    "selected",
    "summarise",
    "summarize",
    "summary",
    "task",
    "went",
];

fn terms(question: &str) -> Vec<&str> {
    question
        .split(|ch: char| !ch.is_alphanumeric() && ch != '\'')
        .filter(|word| !word.is_empty())
        .map(|word| match word {
            "how's" | "it's" | "that's" | "what's" => word,
            _ => word.strip_suffix("'s").unwrap_or(word),
        })
        .collect()
}

fn includes(words: &[&str], choices: &[&str]) -> bool {
    words.iter().any(|word| choices.contains(word))
}

fn only_supported(words: &[&str], groups: &[&[&str]]) -> bool {
    words
        .iter()
        .all(|word| REQUEST_WORDS.contains(word) || groups.iter().any(|group| group.contains(word)))
}

/// Resolve the requested read and optional operation for an unattached current job question.
pub(super) fn active_job_query(question: &str) -> Option<ActiveJobQuery> {
    let normalized = normalized_question(question);
    let request =
        without_closing_courtesy(without_opening_courtesy(trim_sentence_end(&normalized)));
    let words = terms(request);
    let job = includes(&words, &["job", "jobs", "task", "tasks"]);
    let actor = includes(&words, &["actor", "actors", "catalog"]);
    let mut operations = [
        (
            actor && includes(&words, &["seed", "seeding"]),
            ActiveJobOperation::SeedActors,
        ),
        (
            includes(&words, &["index", "indexing", "reindex", "reindexing"]),
            ActiveJobOperation::IndexActors,
        ),
        (
            words.contains(&"classifier") && includes(&words, &["train", "training"]),
            ActiveJobOperation::TrainClassifier,
        ),
    ]
    .into_iter()
    .filter_map(|(matched, operation)| matched.then_some(operation));
    let operation = operations.next();
    let active_scope = operation.is_some()
        || includes(&words, WORKSTATION_WORDS)
        || includes(
            &words,
            &[
                "my",
                "our",
                "this",
                "current",
                "currently",
                "active",
                "running",
                "queued",
                "paused",
                "recent",
                "latest",
                "now",
            ],
        )
        || words
            .windows(2)
            .any(|words| matches!(words, ["the", "job" | "task"]));
    if (!job && operation.is_none())
        || !active_scope
        || includes(&words, LOG_WORDS)
        || operations.next().is_some()
        || words.windows(2).any(|words| {
            matches!(
                words,
                [
                    "a" | "an" | "completed" | "failed" | "finished",
                    "job" | "jobs" | "task" | "tasks"
                ]
            )
        })
        || !only_supported(
            &words,
            &[
                PRESENT_WORDS,
                STATUS_WORDS,
                PROGRESS_WORDS,
                WORKSTATION_WORDS,
                &[
                    "actor",
                    "actors",
                    "build",
                    "catalog",
                    "classifier",
                    "check",
                    "index",
                    "indexing",
                    "job",
                    "jobs",
                    "list",
                    "rebuild",
                    "recent",
                    "reindex",
                    "reindexing",
                    "search",
                    "seed",
                    "seeding",
                    "summarise",
                    "summarize",
                    "task",
                    "tasks",
                    "train",
                    "training",
                ],
            ],
        )
    {
        return None;
    }
    let read = if asks_job_progress(&words) {
        ActiveJobRead::Progress
    } else if includes(&words, STATUS_WORDS) {
        ActiveJobRead::Status
    } else {
        return None;
    };
    let mut states = words.windows(2).filter_map(|words| match words {
        ["running", "job" | "jobs" | "task" | "tasks"] => Some("running"),
        ["queued", "job" | "jobs" | "task" | "tasks"] => Some("queued"),
        ["paused", "job" | "jobs" | "task" | "tasks"] => Some("paused"),
        _ => None,
    });
    let state = states.next();
    if states.next().is_some() {
        return None;
    }
    Some(ActiveJobQuery {
        read,
        operation,
        state,
    })
}

fn asks_job_progress(words: &[&str]) -> bool {
    includes(
        words,
        &[
            "progress",
            "remaining",
            "remains",
            "percent",
            "percentage",
            "processed",
            "left",
        ],
    ) || words.contains(&"far") && words.contains(&"along")
        || includes(words, &["much", "many"])
            && includes(
                words,
                &[
                    "work",
                    "complete",
                    "completed",
                    "done",
                    "finished",
                    "records",
                    "rows",
                ],
            )
}

fn selected_activity(question: &str, source: Option<ChatSourceKind>) -> Option<Question> {
    let words = terms(question);
    if !only_supported(
        &words,
        &[
            PRESENT_WORDS,
            STATUS_WORDS,
            PROGRESS_WORDS,
            LOG_WORDS,
            CAUSE_WORDS,
            ACTIVITY_WORDS,
        ],
    ) || words
        .windows(2)
        .any(|words| matches!(words, ["a" | "an", "job" | "task" | "cycle"]))
    {
        return None;
    }
    let job = includes(&words, &["job", "task"]);
    let cycle = words.contains(&"cycle");
    if job && cycle {
        return None;
    }
    let progress = asks_job_progress(&words);
    let declared = if job {
        Some(ChatSourceKind::Job)
    } else if cycle {
        Some(ChatSourceKind::Cycle)
    } else if progress && includes(&words, &["it", "its", "this", "that"]) {
        Some(ChatSourceKind::Job)
    } else {
        None
    };
    let kind = declared
        .or(source)
        .filter(|kind| matches!(kind, ChatSourceKind::Job | ChatSourceKind::Cycle))?;
    if includes(&words, CAUSE_WORDS) || words.contains(&"explain") {
        Some(Question::ExplainSelected)
    } else if includes(&words, LOG_WORDS) {
        Some(Question::ContextLogs(kind))
    } else if progress && kind == ChatSourceKind::Job {
        Some(Question::JobProgress)
    } else if includes(&words, STATUS_WORDS) {
        Some(Question::ContextStatus(kind))
    } else {
        None
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum FollowUp {
    Compare,
    Refresh,
    Reason,
}

fn follow_up(question: &str) -> Option<FollowUp> {
    let words = terms(question);
    if !only_supported(
        &words,
        &[
            PRESENT_WORDS,
            &[
                "again",
                "ago",
                "another",
                "answer",
                "anything",
                "before",
                "change",
                "changed",
                "changes",
                "check",
                "compare",
                "comparison",
                "difference",
                "different",
                "earlier",
                "explain",
                "fresh",
                "indexing",
                "job",
                "last",
                "latest",
                "measurement",
                "new",
                "observation",
                "previous",
                "reading",
                "reason",
                "recheck",
                "refresh",
                "same",
                "since",
                "true",
                "update",
                "updated",
                "value",
                "went",
                "why",
                "wrong",
            ],
        ],
    ) {
        return None;
    }
    let earlier = includes(&words, &["earlier", "last", "previous", "before"]);
    let change = includes(&words, &["change", "changes", "changed"]);
    let comparison = includes(
        &words,
        &["compare", "comparison", "difference", "different"],
    );
    if earlier && comparison
        || change && (earlier || !words.contains(&"job"))
        || words.contains(&"still") && includes(&words, &["same", "true"])
    {
        return Some(FollowUp::Compare);
    }
    if includes(&words, &["why", "reason", "wrong"]) && !words.contains(&"job") {
        return Some(FollowUp::Reason);
    }
    let reread = includes(&words, &["fresh", "new", "another", "updated"])
        && includes(&words, &["reading", "measurement", "observation", "check"]);
    let refresh = includes(&words, &["again", "refresh", "recheck", "now"]) || reread;
    (refresh && !comparison && !earlier && !words.contains(&"job")).then_some(FollowUp::Refresh)
}

fn asks_to_recall(question: &str) -> bool {
    let words = terms(question);
    if !only_supported(
        &words,
        &[&[
            "answer",
            "ask",
            "asked",
            "conversation",
            "discuss",
            "discussed",
            "discussion",
            "earlier",
            "exchange",
            "gave",
            "just",
            "last",
            "previous",
            "question",
            "recall",
            "recap",
            "remind",
            "reply",
            "said",
            "say",
            "summarise",
            "summarize",
            "talk",
            "talked",
            "talking",
        ]],
    ) {
        return false;
    }
    let subject = includes(
        &words,
        &[
            "answer",
            "conversation",
            "discussion",
            "exchange",
            "question",
            "reply",
        ],
    );
    let recall = includes(
        &words,
        &["recall", "recap", "remind", "summarise", "summarize"],
    );
    let earlier = includes(&words, &["earlier", "just", "last", "previous"]);
    let spoken = includes(
        &words,
        &[
            "ask",
            "asked",
            "say",
            "said",
            "discuss",
            "discussed",
            "talk",
            "talked",
            "talking",
        ],
    );
    let speaker = includes(&words, &["i", "you", "we"]);
    (recall || earlier) && subject
        || spoken && speaker && (earlier || includes(&words, &["did", "were"]))
}

fn without_opening_courtesy(question: &str) -> &str {
    let question = GREETINGS
        .iter()
        .find_map(|salutation| {
            let rest = question.strip_prefix(*salutation)?;
            strip_any_prefix(rest, &[", ", "! ", ". ", " "])
        })
        .or_else(|| {
            strip_any_prefix(
                question,
                &["thanks, ", "thanks! ", "thank you, ", "thank you! "],
            )
        })
        .unwrap_or(question);
    strip_any_prefix(question, &["please, ", "please "]).unwrap_or(question)
}

fn without_closing_courtesy(question: &str) -> &str {
    strip_any_suffix(
        question,
        &[
            ", please",
            " please",
            ", thanks",
            " thanks",
            ", thank you",
            " thank you",
        ],
    )
    .map_or(question, trim_sentence_end)
}

fn trim_sentence_end(value: &str) -> &str {
    value.trim_end_matches(['?', '.', '!']).trim_end()
}

fn status_checks(query: &str) -> Option<StatusChecks> {
    let query = strip_any_prefix(
        query,
        &[
            "list ",
            "summarize ",
            "summarise ",
            "explain ",
            "which ",
            "what ",
            "why are ",
            "how many ",
            "are there any ",
        ],
    )
    .unwrap_or(query);
    let query = strip_any_prefix(query, &["the ", "tthe "]).unwrap_or(query);
    let query = strip_any_prefix(query, &["current ", "live "]).unwrap_or(query);
    let query = strip_any_suffix(query, &[" on this workstation", " for this workstation"])
        .unwrap_or(query);
    let query = strip_any_suffix(query, &[" about", " are there"]).unwrap_or(query);
    for subject in [
        "workstation status checks",
        "workstation status check",
        "backend status checks",
        "backend status check",
        "status checks",
        "status check",
        "checks",
        "check",
    ] {
        if query == subject && subject.contains("status") {
            return Some(StatusChecks::All);
        }
        let group = query
            .strip_suffix(subject)
            .and_then(|group| group.strip_suffix(' '))
            .or_else(|| query.strip_prefix(subject)?.strip_prefix(' '));
        if let Some(group) = group.and_then(status_check_group) {
            return Some(group);
        }
    }
    let words = terms(query);
    const CHECK_WORDS: &[&str] = &[
        "attention",
        "block",
        "blocked",
        "blockers",
        "check",
        "checks",
        "failed",
        "failing",
        "green",
        "health",
        "many",
        "need",
        "needs",
        "not",
        "pass",
        "passed",
        "passing",
        "readiness",
        "ready",
        "red",
        "status",
        "unresolved",
    ];
    if !includes(&words, &["check", "checks"])
        || !only_supported(&words, &[PRESENT_WORDS, WORKSTATION_WORDS, CHECK_WORDS])
    {
        return None;
    }
    let passed = includes(&words, &["green", "pass", "passed", "passing", "ready"]);
    let failed = includes(&words, &["failed", "failing", "red"]);
    let unresolved = includes(&words, &["attention", "blocked", "blockers", "unresolved"]);
    match (passed, failed, unresolved) {
        (true, false, false) if words.contains(&"not") => Some(StatusChecks::NotPassed),
        (true, false, false) => Some(StatusChecks::Passed),
        (false, true, false) if !words.contains(&"not") => Some(StatusChecks::Failed),
        (false, false, true) if !words.contains(&"not") => Some(StatusChecks::Unresolved),
        (false, false, false) if words.contains(&"status") => Some(StatusChecks::All),
        _ => None,
    }
}

fn status_check_group(group: &str) -> Option<StatusChecks> {
    let group = strip_any_prefix(group, &["are ", "is ", "have ", "has "]).unwrap_or(group);
    let group = group.strip_prefix("still ").unwrap_or(group);
    Some(match group {
        "green" | "passed" | "passing" | "ready" => StatusChecks::Passed,
        "not passed" => StatusChecks::NotPassed,
        "red" | "failed" | "failing" => StatusChecks::Failed,
        "unresolved" | "need attention" | "needs attention" => StatusChecks::Unresolved,
        _ => return None,
    })
}

fn status_checks_follow_up(query: &str) -> Option<Question> {
    let query = strip_any_prefix(
        query,
        &[
            "can you ",
            "could you ",
            "would you ",
            "what about ",
            "list ",
            "name ",
            "which ",
        ],
    )
    .unwrap_or(query);
    let query = strip_any_prefix(query, &["list ", "name ", "the "]).unwrap_or(query);
    if matches!(query, "ones" | "those" | "them" | "of those") {
        return Some(Question::StatusChecksFollowUp(StatusChecks::All, None));
    }
    let (count, group) = query
        .split_once(' ')
        .and_then(|(first, rest)| Some((first.parse::<usize>().ok()?, rest)))
        .map_or((None, query), |(count, rest)| (Some(count), rest));
    let group = strip_any_suffix(group, &[" one", " ones"])
        .or_else(|| strip_any_prefix(group, &["ones ", "of those ", "those ", "that "]))?;
    Some(Question::StatusChecksFollowUp(
        status_check_group(group)?,
        count,
    ))
}

fn metric(query: &str) -> Option<Metric> {
    host_usage(query).or_else(|| job_count(query))
}

fn job_count(query: &str) -> Option<Metric> {
    let words = terms(query);
    const JOB_COUNT_WORDS: &[&str] = &[
        "24",
        "count",
        "depth",
        "ended",
        "enqueued",
        "failed",
        "failure",
        "failures",
        "hour",
        "hours",
        "job",
        "jobs",
        "last",
        "many",
        "number",
        "past",
        "previous",
        "progress",
        "queue",
        "queued",
        "retry",
        "retrying",
        "retries",
        "running",
        "scheduled",
        "waiting",
        "within",
    ];
    if !includes(&words, &["job", "jobs"])
        || !only_supported(&words, &[PRESENT_WORDS, WORKSTATION_WORDS, JOB_COUNT_WORDS])
    {
        return None;
    }
    let count =
        includes(&words, &["any", "count", "depth", "many", "number"]) || query.starts_with("are ");
    if !count {
        return None;
    }
    let states = [
        (
            Metric::QueuedJobs,
            includes(&words, &["queued", "queue", "enqueued"]),
        ),
        (
            Metric::RunningJobs,
            includes(&words, &["running", "progress"]),
        ),
        (
            Metric::RetryingJobs,
            includes(&words, &["retry", "retrying", "retries"]),
        ),
        (
            Metric::FailedJobs,
            includes(&words, &["failed", "failure", "failures"]),
        ),
    ];
    let mut requested = states
        .into_iter()
        .filter_map(|(metric, wanted)| wanted.then_some(metric));
    let metric = requested.next()?;
    if requested.next().is_some() {
        return None;
    }
    let window = includes(
        &words,
        &["24", "hour", "hours", "last", "past", "previous", "within"],
    );
    if window
        && (metric != Metric::FailedJobs
            || !words
                .windows(2)
                .any(|window| matches!(window, ["24", "hour" | "hours"]))
            || !includes(&words, &["last", "past", "previous", "within"]))
    {
        return None;
    }
    Some(metric)
}

fn workstation_jobs_query(query: &str) -> &str {
    strip_any_suffix(query, &[" on this workstation", " for this workstation"]).unwrap_or(query)
}

fn host_resource_query(query: &str) -> &str {
    let host_query = strip_any_prefix(
        query,
        &[
            "api host's ",
            "api host ",
            "backend host's ",
            "backend host ",
            "workstation's ",
            "workstation ",
            "this workstation's ",
            "this workstation ",
            "our ",
        ],
    )
    .unwrap_or(query);
    let host_query = strip_any_suffix(
        host_query,
        &[
            " on the api host",
            " of the api host",
            " on the backend host",
            " on this workstation",
            " on the workstation",
            " on workstation",
            " in this workstation",
            " in the workstation",
            " in workstation",
        ],
    )
    .unwrap_or(host_query);
    strip_any_prefix(host_query, &["current ", "live "]).unwrap_or(host_query)
}

fn host_resources(query: &str) -> bool {
    if matches!(
        query,
        "how are our resources looking" | "how are we doing on resources"
    ) {
        return true;
    }
    let query =
        strip_any_prefix(query, &["how is ", "how's ", "how are we doing on "]).unwrap_or(query);
    let query = host_resource_query(strip_article(query));
    let usage = strip_any_suffix(
        query,
        &[
            " usage",
            " utilization",
            " utilisation",
            " consumption",
            " use",
        ],
    );
    match usage.unwrap_or(query) {
        "resources"
        | "host resources"
        | "system resources"
        | "resource snapshot"
        | "host resource snapshot"
        | "resource pressure"
        | "host resource pressure"
        | "which resource is under the most pressure"
        | "which resource has the highest usage"
        | "cpu, memory, and disk"
        | "cpu, memory and disk"
        | "cpu memory and disk"
        | "cpu, ram, and disk"
        | "cpu, ram and disk" => true,
        "resource"
        | "host resource"
        | "system resource"
        | "cpu usage, memory usage, and disk"
        | "cpu usage, memory usage and disk" => usage.is_some(),
        _ => false,
    }
}

fn host_usage(query: &str) -> Option<Metric> {
    let words = terms(query);
    const RESOURCES: &[&str] = &["cpu", "disk", "memory", "processor", "ram"];
    const USAGE: &[&str] = &[
        "consumption",
        "usage",
        "use",
        "used",
        "using",
        "utilisation",
        "utilization",
    ];
    if !includes(&words, USAGE)
        || !only_supported(
            &words,
            &[
                PRESENT_WORDS,
                WORKSTATION_WORDS,
                RESOURCES,
                USAGE,
                &[
                    "api",
                    "host",
                    "much",
                    "occupancy",
                    "percent",
                    "percentage",
                    "space",
                    "system",
                    "we're",
                ],
            ],
        )
    {
        return None;
    }
    let used = [
        (Metric::Cpu, includes(&words, &["cpu", "processor"])),
        (Metric::Memory, includes(&words, &["memory", "ram"])),
        (Metric::Disk, words.contains(&"disk")),
    ];
    let mut requested = used
        .into_iter()
        .filter_map(|(metric, wanted)| wanted.then_some(metric));
    let metric = requested.next()?;
    requested.next().is_none().then_some(metric)
}

fn jobs_summary(query: &str) -> bool {
    matches!(
        workstation_jobs_query(query),
        "job counts"
            | "workstation job counts"
            | "job activity"
            | "workstation job activity"
            | "job summary"
            | "jobs summary"
            | "summary of jobs"
            | "overview of jobs"
            | "job queue overview"
            | "how busy is the job queue"
            | "summarize jobs"
            | "summarise jobs"
            | "how are the jobs doing"
            | "happening with jobs"
            | "queued, running, and retrying job counts"
            | "queued, running and retrying job counts"
            | "how many jobs are queued, running, and retrying"
            | "how many jobs are queued, running and retrying"
    )
}

fn readiness(question: &str, query: &str) -> Option<ReadinessCheckId> {
    match question {
        "have actors been seeded"
        | "have the actors been seeded"
        | "does the actor catalog have data"
        | "does the catalog need seeding"
        | "is the actor catalog empty"
        | "is the actor catalog unseeded"
        | "is the catalog empty" => return Some(ReadinessCheckId::ActorCatalog),
        "is the classifier trained"
        | "has the classifier been trained"
        | "is the legacy natural classifier trained"
        | "has the legacy natural classifier been trained" => {
            return Some(ReadinessCheckId::ClassifierTraining);
        }
        "can actor search receive queries"
        | "can the actor search index receive queries"
        | "can't actor search receive queries"
        | "can't the actor search index receive queries" => {
            return Some(ReadinessCheckId::ActorSearch)
        }
        _ => {}
    }

    let query = query.strip_prefix("current ").unwrap_or(query);
    let subject = health_subject(query)
        .or_else(|| how_is_subject(question))
        .or_else(|| {
            let subject = strip_any_prefix(question, &["is ", "isn't ", "has "])?;
            strip_any_suffix(
                subject,
                &[
                    " not ready",
                    " not applicable",
                    " ready for use",
                    " ready to use",
                    " ready",
                    " healthy",
                    " working",
                    " operational",
                    " responding",
                    " reachable",
                    " unavailable",
                    " available",
                    " unknown",
                    " degraded",
                    " online",
                    " down",
                    " up",
                    " up and running",
                    " running",
                    " been seeded",
                    " seeded",
                ],
            )
        })?;
    match strip_article(subject) {
        "gateway" | "api gateway" | "backend gateway" => Some(ReadinessCheckId::Gateway),
        "database" | "datastore" | "data store" | "database service" => {
            Some(ReadinessCheckId::Datastore)
        }
        "jobs" | "jobs service" | "job service" => Some(ReadinessCheckId::Jobs),
        "brain" | "brain service" => Some(ReadinessCheckId::Brain),
        "control" | "control service" => Some(ReadinessCheckId::Control),
        "nlp" | "nlp service" | "natural language processing" => Some(ReadinessCheckId::Nlp),
        "classifier" | "classifier service" => Some(ReadinessCheckId::Classifier),
        "actor catalog" | "catalog" => Some(ReadinessCheckId::ActorCatalog),
        "actor search" | "actor index" | "actor search index" => {
            Some(ReadinessCheckId::ActorSearch)
        }
        "classifier inference"
        | "atlas inference"
        | "atlas rust bert inference"
        | "rust bert inference" => Some(ReadinessCheckId::ClassifierInference),
        "classifier training"
        | "natural training"
        | "legacy natural training"
        | "natural classifier training" => Some(ReadinessCheckId::ClassifierTraining),
        _ => None,
    }
}

fn summary(question: &str, query: &str) -> bool {
    if readiness_blockers(question)
        || matches!(
            question,
            "how's everything"
                | "how's everything doing"
                | "how's everything looking"
                | "how is everything"
                | "how is everything doing"
                | "how is everything looking"
                | "is everything okay"
                | "is everything ok"
        )
    {
        return true;
    }
    let query = strip_any_prefix(question, &["summarize ", "summarise "]).unwrap_or(query);
    let query = strip_article(query);
    let query = strip_any_prefix(query, &["overall ", "current "]).unwrap_or(query);
    if let Some(subject) = strip_any_prefix(
        query,
        &[
            "can you give me the big picture on ",
            "could you give me the big picture on ",
            "give me the big picture on ",
            "big picture on ",
        ],
    ) {
        return matches!(
            subject,
            "this workstation" | "the workstation" | "the backend"
        );
    }
    health_subject(query)
        .or_else(|| how_is_subject(question))
        .or_else(|| {
            strip_any_prefix(question, &["is ", "isn't "]).and_then(|subject| {
                strip_any_suffix(subject, &[" healthy", " ready", " operational"])
            })
        })
        .is_some_and(|subject| {
            let subject =
                strip_any_prefix(subject, &["the ", "this ", "my ", "our "]).unwrap_or(subject);
            matches!(subject, "backend" | "workstation")
        })
}

pub(super) fn asks_for_readiness_blockers(question: &str) -> bool {
    let normalized = normalized_question(question);
    readiness_blockers(without_closing_courtesy(without_opening_courtesy(
        trim_sentence_end(&normalized),
    )))
}

fn readiness_blockers(question: &str) -> bool {
    matches!(
        question,
        "what needs attention"
            | "does anything need attention"
            | "is anything wrong"
            | "any problems with this workstation"
            | "any problems with the workstation"
            | "any blockers on this workstation"
            | "are there any problems with this workstation"
            | "is anything wrong with this workstation"
    )
}

fn health_subject(query: &str) -> Option<&str> {
    strip_any_prefix(
        query,
        &["status of ", "state of ", "readiness of ", "health of "],
    )
    .or_else(|| {
        strip_any_suffix(
            query,
            &[
                " status update",
                " status",
                " readiness",
                " health",
                " health summary",
            ],
        )
    })
}

fn how_is_subject(question: &str) -> Option<&str> {
    let subject = strip_any_prefix(question, &["how is ", "how's "])?;
    Some(strip_any_suffix(subject, &[" doing", " looking", " holding up"]).unwrap_or(subject))
}

fn strip_article(value: &str) -> &str {
    value.strip_prefix("the ").unwrap_or(value)
}

fn strip_any_prefix<'a>(value: &'a str, patterns: &[&str]) -> Option<&'a str> {
    patterns
        .iter()
        .find_map(|pattern| value.strip_prefix(pattern))
}

fn strip_any_suffix<'a>(value: &'a str, patterns: &[&str]) -> Option<&'a str> {
    patterns
        .iter()
        .find_map(|pattern| value.strip_suffix(pattern))
}

#[cfg(test)]
mod tests {
    use super::Metric;
    use super::Question;
    use super::StatusChecks;
    use fleetworks_contracts::chat::ChatSourceKind;
    use fleetworks_contracts::chat::ChatSourceReference;
    use fleetworks_contracts::readiness::ReadinessCheckId;

    fn classify(prompt: &str) -> Question {
        super::classify(prompt)
    }

    #[test]
    fn studio_selection_questions_require_an_attached_job() {
        let job = ChatSourceReference::new(ChatSourceKind::Job, "studio-job".into()).unwrap();
        for (prompt, topic) in [
            (
                "Why was this lens selected?",
                super::ProductTopic::Selection,
            ),
            (
                "Why did Studio pick this lens?",
                super::ProductTopic::Selection,
            ),
            (
                "Which candidates were rejected?",
                super::ProductTopic::Alternatives,
            ),
            (
                "What other lenses were considered?",
                super::ProductTopic::Alternatives,
            ),
        ] {
            assert_eq!(super::product_topic(prompt), Some(topic), "{prompt}");
            assert_eq!(
                super::classify_source(prompt, &job),
                Question::ExplainSelected,
                "{prompt}"
            );
            assert_eq!(
                super::classify_general(prompt),
                Question::Unsupported,
                "{prompt}"
            );
            assert_ne!(
                super::classify_with_source(prompt, Some(ChatSourceKind::Cycle)),
                Question::ExplainSelected,
                "{prompt}"
            );
        }
    }

    #[test]
    fn explicit_source_questions_keep_exact_kind_and_readiness_id() {
        use super::classify_source;

        let job = ChatSourceReference::new(ChatSourceKind::Job, "one-job".into()).unwrap();
        let readiness =
            ChatSourceReference::new(ChatSourceKind::Readiness, "actor_search".into()).unwrap();
        for (prompt, expected) in [
            ("How much of this job is complete?", Question::JobProgress),
            (
                "What percentage of this job is complete?",
                Question::JobProgress,
            ),
            ("How far along is it?", Question::JobProgress),
            (
                "What is the current status of this job?",
                Question::ContextStatus(ChatSourceKind::Job),
            ),
            ("What happened with this job?", Question::ExplainSelected),
            ("What drove the change?", Question::ExplainSelected),
            ("Show the breakdown, please.", Question::ExplainSelected),
            ("Are these links confirmed?", Question::ExplainSelected),
            ("Is there target leakage?", Question::ExplainSelected),
            ("How many rows were checked?", Question::ExplainSelected),
            (
                "Show the selected job's logs.",
                Question::ContextLogs(ChatSourceKind::Job),
            ),
        ] {
            assert_eq!(classify_source(prompt, &job), expected, "{prompt}");
        }
        for prompt in [
            "Is actor search ready now?",
            "What happened with this readiness check?",
            "What happened with this cycle?",
            "Why did the indexing job fail?",
            "Which job failed?",
            "How far along is job other-job?",
            "Show the breakdown for another job.",
            "How far along is this job, and what is RAM?",
        ] {
            assert_eq!(
                classify_source(prompt, &job),
                Question::Unsupported,
                "{prompt}"
            );
        }
        for prompt in [
            "Is actor search ready now?",
            "Is this readiness check ready now?",
            "Why is this readiness check in its current state?",
            "What happened with this readiness check?",
            "What about now?",
        ] {
            assert_eq!(
                classify_source(prompt, &readiness),
                Question::ExplainSelected,
                "{prompt}"
            );
        }
        for prompt in [
            "Is the gateway ready?",
            "What happened with this job?",
            "What are our status checks?",
            "What is the current memory usage?",
            "Who is Obama?",
        ] {
            assert_eq!(
                classify_source(prompt, &readiness),
                Question::Unsupported,
                "{prompt}"
            );
        }
    }

    #[test]
    fn general_questions_require_independent_current_workstation_intent() {
        use super::classify_general;

        for (prompt, expected) in [
            (
                "What is our workstation status right now?",
                Question::Summary,
            ),
            (
                "Which resource is under the most pressure?",
                Question::HostResources,
            ),
            (
                "How much memory is the workstation using?",
                Question::Metric(Metric::Memory),
            ),
            ("What jobs are running?", Question::RunningJobList),
            ("What is the current workstation status?", Question::Summary),
            ("What is the current job activity?", Question::JobsSummary),
            ("What is our resource usage?", Question::HostResources),
            (
                "Does the catalog need seeding?",
                Question::Readiness(ReadinessCheckId::ActorCatalog),
            ),
            (
                "Show me the workstation status checks.",
                Question::StatusChecks(StatusChecks::All),
            ),
            (
                "Which status checks are unresolved?",
                Question::StatusChecks(StatusChecks::Unresolved),
            ),
        ] {
            assert_eq!(classify_general(prompt), expected, "{prompt}");
        }
        assert!(matches!(
            classify_general("How far along is the running job?"),
            Question::ActiveJob(_)
        ));
        for prompt in [
            "Who is Obama?",
            "Can you repeat your last answer?",
            "What was the memory usage yesterday?",
            "What is the current memory usage, and what is RAM?",
            "Show the latest logs for the running job.",
        ] {
            assert_eq!(classify_general(prompt), Question::Unsupported, "{prompt}");
        }
    }

    #[test]
    fn general_job_queries_require_active_workstation_intent() {
        use super::active_job_query;
        use super::ActiveJobOperation;
        use super::ActiveJobQuery;
        use super::ActiveJobRead;

        for (prompt, read, operation, state) in [
            (
                "How far along is the running job?",
                ActiveJobRead::Progress,
                None,
                Some("running"),
            ),
            (
                "Show the current actor seed progress.",
                ActiveJobRead::Progress,
                Some(ActiveJobOperation::SeedActors),
                None,
            ),
            (
                "What is the state of the indexing job?",
                ActiveJobRead::Status,
                Some(ActiveJobOperation::IndexActors),
                None,
            ),
        ] {
            assert_eq!(
                active_job_query(prompt),
                Some(ActiveJobQuery {
                    read,
                    operation,
                    state
                }),
                "{prompt}"
            );
        }
        for prompt in [
            "What are job logs?",
            "Could you show the latest log for our running job?",
            "Show the current job status and logs.",
            "How far along is it?",
            "Show the latest logs for the failed job.",
            "How far along was the actor seed yesterday?",
            "Stop my running job.",
            "Show me logs for all jobs.",
            "What is the capital of Japan?",
        ] {
            assert!(active_job_query(prompt).is_none(), "{prompt}");
        }
    }

    #[test]
    fn recognizes_standalone_greetings() {
        for question in ["hi", "  Hello there! ", "Good morning.", "Hi, how are you?"] {
            assert_eq!(classify(question), Question::Greeting, "{question}");
        }
    }

    #[test]
    fn recognizes_conversational_intents_without_inferring_a_subject() {
        for (question, intent) in [
            ("Thanks a lot!", Question::Acknowledgement),
            ("Okay, thanks.", Question::Acknowledgement),
            ("Got it!", Question::Acknowledgement),
            ("Can you help?", Question::Help),
            ("What can I ask you?", Question::Help),
            ("How do I set up this workstation?", Question::Help),
            ("And now?", Question::FollowUp),
            ("Thanks, has that changed?", Question::FollowUp),
            ("Could you check again?", Question::FollowUp),
            ("What does this mean?", Question::ExplainSelected),
            (
                "What happened with this readiness check?",
                Question::ExplainSelected,
            ),
            ("Explain this, please.", Question::ExplainSelected),
            ("What is happening here?", Question::ExplainSelected),
            ("Tell me about this.", Question::ExplainSelected),
        ] {
            assert_eq!(classify(question), intent, "{question}");
        }
    }

    #[test]
    fn composes_selected_activity_intent_from_subject_and_requested_information() {
        for (prompt, kind, expected) in [
            (
                "Status?",
                ChatSourceKind::Job,
                Question::ContextStatus(ChatSourceKind::Job),
            ),
            (
                "Could you give me the attached task's current stage?",
                ChatSourceKind::Job,
                Question::ContextStatus(ChatSourceKind::Job),
            ),
            (
                "Is that job still running?",
                ChatSourceKind::Job,
                Question::ContextStatus(ChatSourceKind::Job),
            ),
            (
                "What percentage of it is already complete?",
                ChatSourceKind::Job,
                Question::JobProgress,
            ),
            (
                "How much work remains for the selected task?",
                ChatSourceKind::Job,
                Question::JobProgress,
            ),
            (
                "What percentage of this paused job is complete?",
                ChatSourceKind::Job,
                Question::JobProgress,
            ),
            (
                "How far along was the failed job?",
                ChatSourceKind::Job,
                Question::JobProgress,
            ),
            (
                "Could you explain why the attached job failed?",
                ChatSourceKind::Job,
                Question::ExplainSelected,
            ),
            (
                "Can you show me warnings from its logs?",
                ChatSourceKind::Job,
                Question::ContextLogs(ChatSourceKind::Job),
            ),
            (
                "Has it already finished?",
                ChatSourceKind::Cycle,
                Question::ContextStatus(ChatSourceKind::Cycle),
            ),
            (
                "What is the status of Project Gemini?",
                ChatSourceKind::Job,
                Question::Unsupported,
            ),
            (
                "How far along is the James Webb telescope project?",
                ChatSourceKind::Job,
                Question::Unsupported,
            ),
            (
                "What is a job status?",
                ChatSourceKind::Job,
                Question::Unsupported,
            ),
            (
                "Stop this job and show the status.",
                ChatSourceKind::Job,
                Question::Unsupported,
            ),
            (
                "Show all workstation jobs' logs.",
                ChatSourceKind::Job,
                Question::Unsupported,
            ),
        ] {
            assert_eq!(
                super::classify_with_source(prompt, Some(kind)),
                expected,
                "{prompt}"
            );
        }
        assert_eq!(classify("Status?"), Question::Unsupported);
    }

    #[test]
    fn distinguishes_fresh_followups_comparisons_and_recall() {
        for prompt in [
            "Give me a fresh reading.",
            "Could you recheck it?",
            "And now?",
        ] {
            assert_eq!(classify(prompt), Question::FollowUp, "{prompt}");
            assert!(!super::requests_comparison(prompt), "{prompt}");
        }
        for prompt in [
            "How does this compare to your earlier measurement?",
            "Could you compare it with the previous observation?",
            "Was it different than before?",
            "What changed in the indexing job since the last check?",
        ] {
            assert_eq!(classify(prompt), Question::FollowUp, "{prompt}");
            assert!(super::requests_comparison(prompt), "{prompt}");
        }
        for prompt in [
            "Can you remind me of your previous reply?",
            "What was the last answer you gave me?",
            "Recap our earlier discussion.",
        ] {
            assert_eq!(classify(prompt), Question::Recall, "{prompt}");
        }
        for prompt in [
            "Compare RAM with disk.",
            "Could you check the index again last week?",
            "What did you say about yesterday's weather?",
        ] {
            assert_eq!(classify(prompt), Question::Unsupported, "{prompt}");
            assert!(!super::requests_comparison(prompt), "{prompt}");
        }
    }

    #[test]
    fn composes_scoped_live_metrics_and_check_groups() {
        for (prompt, expected) in [
            (
                "How much memory does this workstation use?",
                Question::Metric(Metric::Memory),
            ),
            (
                "What percentage of the backend host's disk space is currently used?",
                Question::Metric(Metric::Disk),
            ),
            (
                "How many jobs ended in failure within the past 24 hours?",
                Question::Metric(Metric::FailedJobs),
            ),
            (
                "Can you give me the number of enqueued local jobs?",
                Question::Metric(Metric::QueuedJobs),
            ),
            (
                "Which of our current backend readiness checks need attention?",
                Question::StatusChecks(StatusChecks::Unresolved),
            ),
            (
                "How much memory does another host use?",
                Question::Unsupported,
            ),
            (
                "How many jobs ended in failure within the past 12 hours?",
                Question::Unsupported,
            ),
            (
                "Which status checks on the other workstation failed?",
                Question::Unsupported,
            ),
        ] {
            assert_eq!(classify(prompt), expected, "{prompt}");
        }
    }

    #[test]
    fn binds_known_readiness_questions_including_negative_forms_to_one_check() {
        for (question, check) in [
            (
                "What is the state of the gateway?",
                ReadinessCheckId::Gateway,
            ),
            (
                "Please, is the backend gateway ready?",
                ReadinessCheckId::Gateway,
            ),
            (
                "Isn’t the actor catalog ready?",
                ReadinessCheckId::ActorCatalog,
            ),
            (
                "Is the actor catalog not ready?",
                ReadinessCheckId::ActorCatalog,
            ),
            (
                "Has the actor catalog been seeded?",
                ReadinessCheckId::ActorCatalog,
            ),
            ("Is the catalog empty?", ReadinessCheckId::ActorCatalog),
            ("ACTOR_SEARCH health", ReadinessCheckId::ActorSearch),
            (
                "What is the current status of the Jobs service?",
                ReadinessCheckId::Jobs,
            ),
            ("Is the Jobs service ready?", ReadinessCheckId::Jobs),
            ("How's the Jobs service doing?", ReadinessCheckId::Jobs),
            ("How is the database?", ReadinessCheckId::Datastore),
            ("Is the database responding?", ReadinessCheckId::Datastore),
            (
                "Can actor search receive queries?",
                ReadinessCheckId::ActorSearch,
            ),
            (
                "Is classifier inference available?",
                ReadinessCheckId::ClassifierInference,
            ),
        ] {
            assert_eq!(classify(question), Question::Readiness(check), "{question}");
        }
    }

    #[test]
    fn binds_supported_numeric_questions_to_the_requested_measurement() {
        for (question, metric) in [
            ("What's the API host CPU usage?", Metric::Cpu),
            ("How much CPU are we using?", Metric::Cpu),
            ("How much of the CPU is being used?", Metric::Cpu),
            ("What is the CPU usage percentage now?", Metric::Cpu),
            ("What is the current memory usage?", Metric::Memory),
            ("Hi! What is the memory usage?", Metric::Memory),
            (
                "Hi there, could you please check RAM usage?",
                Metric::Memory,
            ),
            ("Hello what's our memory usage, please?", Metric::Memory),
            ("What is the RAM usage? Thanks!", Metric::Memory),
            (
                "How much system memory is currently in use?",
                Metric::Memory,
            ),
            ("how much memory consumption we are at", Metric::Memory),
            ("What's our RAM consumption right now?", Metric::Memory),
            ("How much memory is in use?", Metric::Memory),
            ("What percentage of memory is in use?", Metric::Memory),
            ("What is the disk usage on the backend host?", Metric::Disk),
            (
                "How much disk space is being used at the moment?",
                Metric::Disk,
            ),
            (
                "How many jobs are queued on this workstation?",
                Metric::QueuedJobs,
            ),
            ("How many jobs are running?", Metric::RunningJobs),
            ("How many jobs failed?", Metric::FailedJobs),
            (
                "How many jobs failed in the past 24 hours?",
                Metric::FailedJobs,
            ),
            ("Are jobs running?", Metric::RunningJobs),
            ("Are there any jobs running?", Metric::RunningJobs),
            ("Are there any jobs in the queue?", Metric::QueuedJobs),
            ("Are any jobs waiting to retry?", Metric::RetryingJobs),
            ("How many jobs are in the queue?", Metric::QueuedJobs),
            ("How many jobs are in progress?", Metric::RunningJobs),
            (
                "Number of workstation jobs scheduled to retry?",
                Metric::RetryingJobs,
            ),
            (
                "How many jobs are retrying right now?",
                Metric::RetryingJobs,
            ),
        ] {
            assert_eq!(classify(question), Question::Metric(metric), "{question}");
        }
    }

    #[test]
    fn matches_scoped_job_shorthand() {
        for (question, metric) in [
            ("any jobs running?", Metric::RunningJobs),
            (
                "Any   running jobs on this workstation right now ?",
                Metric::RunningJobs,
            ),
            ("Any jobs currently running?", Metric::RunningJobs),
            ("Any jobs still running?", Metric::RunningJobs),
            ("Any jobs in the queue?", Metric::QueuedJobs),
            ("Any jobs waiting to retry?", Metric::RetryingJobs),
            ("Any failed jobs in the last 24 hours?", Metric::FailedJobs),
        ] {
            assert_eq!(classify(question), Question::Metric(metric), "{question}");
        }

        for question in [
            "Are any jobs running?",
            "Do we have any jobs in progress right now?",
        ] {
            assert_eq!(
                classify(question),
                Question::Metric(Metric::RunningJobs),
                "{question}"
            );
        }
    }

    #[test]
    fn binds_natural_workstation_queries_to_known_evidence() {
        for (question, expected) in [
            (
                "How much RAM is the API host using?",
                Question::Metric(Metric::Memory),
            ),
            (
                "Could you check the host resource snapshot?",
                Question::HostResources,
            ),
            (
                "How busy is the job queue on this workstation?",
                Question::JobsSummary,
            ),
            (
                "Is the actor index ready for use?",
                Question::Readiness(ReadinessCheckId::ActorSearch),
            ),
            (
                "Please show the workstation health summary.",
                Question::Summary,
            ),
            ("Any blockers on this workstation?", Question::Summary),
            (
                "How's this job doing?",
                Question::ContextStatus(ChatSourceKind::Job),
            ),
            (
                "Has this cycle finished?",
                Question::ContextStatus(ChatSourceKind::Cycle),
            ),
            (
                "Any errors or warnings for this job?",
                Question::ContextLogs(ChatSourceKind::Job),
            ),
            (
                "Any errors or warnings for this cycle?",
                Question::ContextLogs(ChatSourceKind::Cycle),
            ),
            ("Which backend am I connected to?", Question::Configuration),
        ] {
            assert_eq!(classify(question), expected, "{question}");
        }
    }

    #[test]
    fn recognizes_grouped_resource_and_job_observations() {
        for (question, intent) in [
            ("What is our resource usage?", Question::HostResources),
            (
                "what is the current resource consumption in workstation?",
                Question::HostResources,
            ),
            (
                "What is this workstation’s resource use?",
                Question::HostResources,
            ),
            (
                "Show disk usage on this workstation.",
                Question::Metric(Metric::Disk),
            ),
            (
                "What are the current host resources?",
                Question::HostResources,
            ),
            (
                "What is the CPU, memory, and disk usage?",
                Question::HostResources,
            ),
            (
                "Show CPU usage, memory usage and disk usage on the backend host",
                Question::HostResources,
            ),
            ("How are the jobs doing?", Question::JobsSummary),
            ("What is the current job activity?", Question::JobsSummary),
            (
                "How many jobs are queued, running, and retrying on this workstation?",
                Question::JobsSummary,
            ),
        ] {
            assert_eq!(classify(question), intent, "{question}");
        }
    }

    #[test]
    fn distinguishes_running_job_names_from_running_job_counts() {
        for prompt in [
            "What jobs are running?",
            "Which jobs are currently running on this workstation?",
            "Show me running jobs.",
            "List current running jobs.",
        ] {
            assert_eq!(classify(prompt), Question::RunningJobList, "{prompt}");
        }
        for prompt in ["How many jobs are running?", "Any jobs running?"] {
            assert_eq!(
                classify(prompt),
                Question::Metric(Metric::RunningJobs),
                "{prompt}"
            );
        }
    }

    #[test]
    fn routes_only_scoped_log_and_configuration_questions() {
        for (prompt, expected) in [
            (
                "What is the workstation configuration?",
                Question::Configuration,
            ),
            ("Is backend inference enabled?", Question::Configuration),
            ("Which Assistant model is active?", Question::Configuration),
            (
                "Show me logs for this job.",
                Question::ContextLogs(ChatSourceKind::Job),
            ),
            (
                "Summarize the logs for this cycle.",
                Question::ContextLogs(ChatSourceKind::Cycle),
            ),
            ("Show me logs for all jobs.", Question::Unsupported),
            (
                "Show me the credentials in the workstation configuration.",
                Question::Unsupported,
            ),
        ] {
            assert_eq!(classify(prompt), expected, "{prompt}");
        }
    }

    #[test]
    fn keeps_classifier_checks_and_explanations_distinct() {
        for (question, intent) in [
            (
                "Is the classifier service ready?",
                Question::Readiness(ReadinessCheckId::Classifier),
            ),
            (
                "Is Atlas Rust-BERT inference ready?",
                Question::Readiness(ReadinessCheckId::ClassifierInference),
            ),
            (
                "What is the state of Legacy Natural training?",
                Question::Readiness(ReadinessCheckId::ClassifierTraining),
            ),
            (
                "Why is the actor catalog not ready?",
                Question::ReadinessExplanation(ReadinessCheckId::ActorCatalog),
            ),
            (
                "Why is the datastore unavailable?",
                Question::ReadinessExplanation(ReadinessCheckId::Datastore),
            ),
            (
                "Why is Atlas Rust-BERT inference unknown?",
                Question::ReadinessExplanation(ReadinessCheckId::ClassifierInference),
            ),
        ] {
            assert_eq!(classify(question), intent, "{question}");
        }
    }

    #[test]
    fn admits_explicit_general_summaries_to_model_inference() {
        for question in [
            "What is the current workstation readiness?",
            "What is the overall backend status?",
            "Summarize backend health.",
            "How's my workstation doing?",
            "What is the health of this workstation?",
            "Give me a workstation status update.",
            "Is the workstation ready?",
            "How's everything?",
            "What needs attention?",
            "Any problems with this workstation?",
        ] {
            assert_eq!(classify(question), Question::Summary, "{question}");
        }
    }

    #[test]
    fn recognizes_contextual_status_check_fragments_without_reclassifying_explicit_questions() {
        let cases = [
            ("what are the 7 failed one?", StatusChecks::Failed, Some(7)),
            (
                "What about the 7 unresolved ones?",
                StatusChecks::Unresolved,
                Some(7),
            ),
            ("Which ones failed?", StatusChecks::Failed, None),
            ("Which of those passed?", StatusChecks::Passed, None),
            ("Could you list them?", StatusChecks::All, None),
            ("Which ones?", StatusChecks::All, None),
        ];
        for (text, selection, count) in cases {
            assert_eq!(
                classify(text),
                Question::StatusChecksFollowUp(selection, count),
                "{text}",
            );
        }
        assert_eq!(
            classify("Which status checks failed?"),
            Question::StatusChecks(StatusChecks::Failed),
        );
        for unrelated in ["Which of those jobs failed?", "What are the 7 recipes?"] {
            assert_eq!(classify(unrelated), Question::Unsupported);
        }
        assert_eq!(classify("What was your last answer?"), Question::Recall);
    }

    #[test]
    fn routes_workstation_status_checks_to_a_scoped_direct_answer() {
        for (prompt, selection) in [
            (
                "what are the current unresolved status checks about?",
                StatusChecks::Unresolved,
            ),
            (
                "Which status checks are unresolved?",
                StatusChecks::Unresolved,
            ),
            (
                "Explain the unresolved status checks on this workstation.",
                StatusChecks::Unresolved,
            ),
            ("Which checks failed?", StatusChecks::Failed),
            ("Show me the workstation status checks.", StatusChecks::All),
            ("what are tthe green status check?", StatusChecks::Passed),
            ("Which status checks have passed?", StatusChecks::Passed),
            (
                "What status checks have not passed?",
                StatusChecks::NotPassed,
            ),
            ("How many green checks are there?", StatusChecks::Passed),
            ("Which backend status checks are red?", StatusChecks::Failed),
        ] {
            assert_eq!(
                classify(prompt),
                Question::StatusChecks(selection),
                "{prompt}"
            );
        }
    }

    #[test]
    fn asks_which_subject_to_check_for_independent_supported_intents() {
        for question in [
            "Summarize backend health and CPU usage.",
            "How many jobs failed and is the gateway ready?",
            "What happened and what is memory usage?",
        ] {
            assert_eq!(classify(question), Question::ChooseSubject, "{question}");
        }
    }

    #[test]
    fn leaves_unsupported_requests_without_a_grounding_source() {
        for question in [
            "How many jobs are running across all workstations?",
            "How many jobs failed in the last 7 days?",
            "Any jobs running on another workstation?",
            "Do we have any jobs running across all workstations?",
            "Any jobs running yesterday?",
            "Any failed jobs in the last 7 days?",
            "Any jobs running and stop them?",
            "Any jobs running? Change the config.",
            "Any errors or warnings for this job since last week?",
            "How much RAM is the API host using for this user?",
            "Which backend am I connected to and what's its token?",
            "Job counts across all workstations.",
            "How are my jobs doing?",
            "Which jobs are running across all workstations?",
            "List running jobs on someone else's workstation.",
            "Show me running jobs and stop them.",
            "What is the CPU temperature?",
            "What is the one-minute CPU load?",
            "How much memory is free?",
            "What is yesterday's memory usage?",
            "What is the current memory usage on my laptop?",
            "How much memory consumption we are at on my laptop?",
            "What is the actor catalog?",
            "Is the workstation registered?",
            "Is the gateway or datastore ready?",
            "List unresolved status checks for all workstations.",
            "Which status checks are green on my laptop?",
            "What is CPU, memory, and disk usage on my laptop?",
            "What is the current resource consumption in workstation A?",
            "What is resource consumption on another workstation?",
            "What is resource consumption by the Assistant process?",
            "What is CPU, memory, and disk usage by user?",
            "What is CPU, memory, disk, and GPU usage?",
            "What is the memory usage? Include gateway status.",
            "Hi! What is the weather?",
            "Good morning, how is the weather?",
            "How's everything in Boston?",
            "Could you check again and show the GPU temperature?",
            "What did you mean by today's weather?",
            "Can you help me set up my phone?",
            "Explain this and tell me about this computer's GPU.",
        ] {
            assert_eq!(classify(question), Question::Unsupported, "{question}");
        }
    }
}
