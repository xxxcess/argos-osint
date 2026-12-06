//! Private protocol between the trusted Inbox QA executor and the model process.
//!
//! This module is also compiled into the isolated worker, without the application's other
//! dependencies. Requests carry the question, authorized evidence, and negotiated
//! response instructions. The companion supplies only the retained context authorized for
//! the current turn.

#[path = "qa_calculation.rs"]
pub mod qa_calculation;

use std::collections::BTreeSet;
use std::io;

use serde::Deserialize;
use serde::Serialize;

pub const QA_WORKER_PROTOCOL: u16 = 1;
pub const QA_CONTEXT_WINDOW_TOKENS: u16 = 256;
pub const QA_LEGACY_STREAMING_WINDOW_TOKENS: u16 = 512;
pub const QA_CONTEXT_USAGE_ENV: &str = "FLEETWORKS_QA_CONTEXT_USAGE";
pub const QA_STREAMING_ENV: &str = "FLEETWORKS_QA_STREAMING";
pub const QA_MODEL_CONTEXT_ENV: &str = "FLEETWORKS_QA_MODEL_CONTEXT";
pub const QA_RESPONSE_PLAN_ENV: &str = "FLEETWORKS_QA_RESPONSE_PLAN";
pub const QA_DECODED_CLARIFICATION_ENV: &str = "FLEETWORKS_QA_DECODED_CLARIFICATION";
pub const QA_GENERAL_DIALOGUE_ENV: &str = "FLEETWORKS_QA_GENERAL_DIALOGUE";
pub const QA_JOB_LOG_CONTEXT_ENV: &str = "FLEETWORKS_QA_JOB_LOG_CONTEXT";
pub const QA_TWO_PASS_ENV: &str = "FLEETWORKS_QA_TWO_PASS";
pub const QA_MODEL_POSITION_BUDGETS_ENV: &str = "FLEETWORKS_QA_MODEL_POSITION_BUDGETS";
pub const QA_INFERENCE_PROFILE_ENV: &str = "FLEETWORKS_QA_INFERENCE_PROFILE";
/// Enables the isolated constrained-choice command (BBK Auto pilot) on a two-pass worker.
pub const QA_CHOICE_ENV: &str = "FLEETWORKS_QA_CHOICE";
/// Largest prompt a constrained choice may carry.
pub const QA_MAX_CHOICE_PROMPT_BYTES: usize = 4096;
/// Most option labels in one constrained choice.
pub const QA_MAX_CHOICE_OPTIONS: usize = 6;
/// Largest prompt a choice reason may carry: the choice prompt plus its label line.
pub const QA_MAX_REASON_PROMPT_BYTES: usize = QA_MAX_CHOICE_PROMPT_BYTES + 64;
/// Most tokens a choice reason may write (about one sentence).
pub const QA_MAX_REASON_TOKENS: u16 = 40;
/// Largest worker-side time budget for a choice reason.
pub const QA_MAX_REASON_BUDGET_MS: u32 = 2_000;
/// Largest reason text the worker may return.
pub const QA_MAX_REASON_BYTES: usize = 320;
pub const QA_REPORTED_INBOX_PREFIX: &str = "Inbox notification groups reported by the desktop.";
pub const QA_MODEL_PINS: &str = include_str!("qa_models.json");
pub const QA_MODEL_TARGET_ENV: &str = "FLEETWORKS_QA_MODEL_TARGET";
pub const QA_DIALOGUE_ENV: &str = "FLEETWORKS_QA_DIALOGUE";
pub const QA_MODEL_REVISION: &str = "564e9b582944a57a3e586bbb98fd6f0a4118db7f";
pub const QA_CHAT_MODEL_REVISION: &str = "0fc9ddf78a1e988dac52e2dac162b0ede4fd74ab";
pub const QA_MODEL_FILES: [(&str, &str); 3] = [
    (
        "config.json",
        "0b5cb15ec08645604ef7085acfaf9c4131158ac22207a76634574cf2771b1515",
    ),
    (
        "vocab.txt",
        "eeaa9875b23b04b4c54ef759d03db9d1ba1554838f8fb26c5d96fa551df93d02",
    ),
    (
        "rust_model.ot",
        "8a9f9b2f153ac9ff230aca4548fa3286be9d2f9ea4eb7e9169665b1a8e983f44",
    ),
];
pub const QA_GENERATOR_FILES: [(&str, &str); 3] = [
    (
        "config.json",
        "439aa0fecf5a5546a1def68b1fc45e538e2c94528ce805378daf091e2bf6e4de",
    ),
    (
        "spiece.model",
        "d60acb128cf7b7f2536e8f38a5b18a05535c9e14c7a355904270e15b0945ea86",
    ),
    (
        "model.safetensors",
        "495fa51e204676f1a857a9fc13c4c89f3f5ba9f480b898cebca02add25e6d749",
    ),
];

/// Pinned generation checkpoints understood by the companion and model process.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum QaModelTarget {
    #[default]
    #[serde(rename = "flan-t5-small")]
    FlanT5Small,
    #[serde(rename = "flan-t5-base")]
    FlanT5Base,
    #[serde(rename = "gpt2-small")]
    Gpt2Small,
    #[serde(rename = "gpt2-medium")]
    Gpt2Medium,
}

impl QaModelTarget {
    pub const ALL: [Self; 4] = [
        Self::FlanT5Base,
        Self::FlanT5Small,
        Self::Gpt2Small,
        Self::Gpt2Medium,
    ];

    pub const fn slug(self) -> &'static str {
        match self {
            Self::FlanT5Small => "flan-t5-small",
            Self::FlanT5Base => "flan-t5-base",
            Self::Gpt2Small => "gpt2-small",
            Self::Gpt2Medium => "gpt2-medium",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::FlanT5Small => "FLAN-T5 Small",
            Self::FlanT5Base => "FLAN-T5 Base",
            Self::Gpt2Small => "GPT-2 Small",
            Self::Gpt2Medium => "GPT-2 Medium",
        }
    }

    pub fn from_slug(slug: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|target| target.slug() == slug)
    }

    pub const fn revision(self) -> &'static str {
        match self {
            Self::FlanT5Small => QA_CHAT_MODEL_REVISION,
            Self::FlanT5Base => "7bcac572ce56db69c1ea7c8af255c5d7c9672fc2",
            Self::Gpt2Small => "607a30d783dfa663caf39e06633721c8d4cfcd7e",
            Self::Gpt2Medium => "6dcaa7a952f72f9298047fd5137cd6e4f05f41da",
        }
    }

    pub const fn weight_bytes(self) -> u64 {
        match self {
            Self::FlanT5Small => 307_867_048,
            Self::FlanT5Base => 990_345_061,
            Self::Gpt2Small => 548_105_171,
            Self::Gpt2Medium => 1_519_984_962,
        }
    }

    /// Prompt budget with space reserved for the reply on decoder-only checkpoints.
    pub const fn input_tokens(self) -> u16 {
        match self.position_tokens() {
            Some(positions) => positions - self.output_tokens(),
            None => QA_LEGACY_STREAMING_WINDOW_TOKENS,
        }
    }

    /// Verified positional capacity of a decoder-only checkpoint.
    pub const fn position_tokens(self) -> Option<u16> {
        match self {
            Self::Gpt2Small | Self::Gpt2Medium => Some(QA_GPT2_POSITIONS),
            Self::FlanT5Small | Self::FlanT5Base => None,
        }
    }

    pub const fn output_tokens(self) -> u16 {
        QA_WRITING_OUTPUT_TOKENS
    }

    /// Whether this checkpoint can run both inference passes.
    pub const fn is_gpt2(self) -> bool {
        matches!(self, Self::Gpt2Small | Self::Gpt2Medium)
    }
}

pub const QA_MAX_DRAFT_BYTES: usize = QA_MAX_DIALOGUE_MESSAGE_BYTES;
pub const QA_MAX_DRAFT_EVENTS: u32 = 128;

pub fn valid_draft_delta(text: &str) -> bool {
    !text.is_empty() && text.len() <= QA_MAX_DRAFT_BYTES && !text.chars().any(char::is_control)
}

/// Room for bounded evidence, JSON escaping, and the envelope.
pub const QA_MAX_FRAME_BYTES: usize = 512 * 1024;
pub const QA_MAX_QUESTION_BYTES: usize = 4 * 1024;
pub const QA_MAX_EVIDENCE_BYTES: usize = 64 * 1024;
pub const QA_MAX_PASSAGES: usize = 16;
pub const QA_MAX_FINDINGS: usize = 3;
pub const QA_MAX_VISIBLE_WORDS: usize = 60;
pub const QA_MAX_DIALOGUE_HISTORY: usize = 2;
pub const QA_MAX_DIALOGUE_MESSAGE_BYTES: usize = 1_024;
pub const QA_MAX_PLAN_NOTE_TOKENS: usize = 64;
pub const QA_GPT2_POSITIONS: u16 = 1_024;
pub const QA_WRITING_OUTPUT_TOKENS: u16 = 128;
pub const QA_MAX_THINKING_TRACE_BYTES: usize = 1_024;
const LIGHT_TWO_PASS_INPUT_TARGET: u16 = 512;
const LEGACY_TWO_PASS_INPUT_MAX: u16 = 800;
const MAX_TRACE_TOKENS: u16 = 96;
const MAX_OBSERVATION_TIME_BYTES: usize = 40;
const MAX_PLAN_NOTE_BYTES: usize = 256;
const THINKING_NOTE_INTRO: &str = "Plan for this turn. ";
const MAX_PLAN_FOCUS_BYTES: usize = 512;
const MAX_ANSWER_BYTES: usize = 32 * 1024;
const MAX_OPAQUE_ID_BYTES: usize = 128;
const MAX_WINDOWS_PER_PASSAGE: usize = 3;

/// Independent prompt budgets and complete decision-record limits for one GPT-2 turn.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct QaInferenceProfile {
    pub thinking_input_target: u16,
    pub thinking_input_max: u16,
    pub writing_input_target: u16,
    pub writing_input_max: u16,
    pub trace_target: u16,
    pub trace_max: u16,
}

impl Default for QaInferenceProfile {
    fn default() -> Self {
        Self {
            thinking_input_target: LIGHT_TWO_PASS_INPUT_TARGET,
            thinking_input_max: LEGACY_TWO_PASS_INPUT_MAX,
            writing_input_target: LIGHT_TWO_PASS_INPUT_TARGET,
            writing_input_max: LEGACY_TWO_PASS_INPUT_MAX,
            trace_target: 64,
            trace_max: MAX_TRACE_TOKENS,
        }
    }
}

impl QaInferenceProfile {
    /// Derive the full input windows for a pinned two-pass model, retaining a light target.
    pub fn for_model(target: QaModelTarget) -> io::Result<Self> {
        let positions = target
            .position_tokens()
            .ok_or_else(|| invalid("QA inference profile requires a positional model"))?;
        let defaults = Self::default();
        let thinking_input_max = positions.saturating_sub(defaults.trace_max);
        let writing_input_max = target.input_tokens();
        let profile = Self {
            thinking_input_target: defaults.thinking_input_target.min(thinking_input_max),
            thinking_input_max,
            writing_input_target: defaults.writing_input_target.min(writing_input_max),
            writing_input_max,
            ..defaults
        };
        profile.validate_for_model(target)?;
        Ok(profile)
    }

    /// Reject zero, inverted and oversized profiles before either pass starts.
    pub fn validate(self) -> io::Result<()> {
        if QaModelTarget::ALL
            .into_iter()
            .filter(|target| target.is_gpt2())
            .any(|target| self.validate_for_model(target).is_ok())
        {
            return Ok(());
        }
        Err(invalid("invalid two-pass QA inference profile"))
    }

    /// Apply the limits of workers that only negotiated the original two-pass protocol.
    pub fn validate_legacy(self) -> io::Result<()> {
        self.validate()?;
        if self.thinking_input_max > LEGACY_TWO_PASS_INPUT_MAX
            || self.writing_input_max > LEGACY_TWO_PASS_INPUT_MAX
        {
            return Err(invalid(
                "QA worker does not support full model position budgets",
            ));
        }
        Ok(())
    }

    /// Reserve the trace and reply positions on the active checkpoint independently.
    pub fn validate_for_model(self, target: QaModelTarget) -> io::Result<()> {
        let positions = target
            .position_tokens()
            .ok_or_else(|| invalid("QA inference profile requires a positional model"))?;
        if !(1..=self.thinking_input_max).contains(&self.thinking_input_target)
            || !(1..=self.writing_input_max).contains(&self.writing_input_target)
            || !(1..=MAX_TRACE_TOKENS).contains(&self.trace_max)
            || !(1..=self.trace_max).contains(&self.trace_target)
            || self.trace_max >= self.writing_input_max
            || self.thinking_input_max > positions.saturating_sub(self.trace_max)
            || self.writing_input_max > target.input_tokens()
        {
            return Err(invalid("invalid two-pass QA inference profile"));
        }
        Ok(())
    }
}

/// Model input usage for one turn. Peak excludes batch padding.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct QaContextUsage {
    pub window_tokens: u16,
    pub peak_input_tokens: u16,
    pub model_windows: u16,
    /// Output positions used by the negotiated Writing pass.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u16>,
    /// Monotonic elapsed time for the negotiated Writing inference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub writing_duration_ms: Option<u64>,
}

impl QaContextUsage {
    pub const fn new(window_tokens: u16, peak_input_tokens: u16, model_windows: u16) -> Self {
        Self {
            window_tokens,
            peak_input_tokens,
            model_windows,
            output_tokens: None,
            writing_duration_ms: None,
        }
    }

    /// Attach the output positions and elapsed time from a negotiated Writing pass.
    pub const fn with_writing_metrics(
        mut self,
        output_tokens: u16,
        writing_duration_ms: u64,
    ) -> Self {
        self.output_tokens = Some(output_tokens);
        self.writing_duration_ms = Some(writing_duration_ms);
        self
    }

    fn is_valid_for(self, request: &QaWorkerRequest) -> bool {
        if let Some(thinking) = &request.thinking {
            let profile = thinking.profile;
            return profile.validate().is_ok()
                && (self.window_tokens == profile.writing_input_target
                    || self.window_tokens == profile.writing_input_max)
                && self.peak_input_tokens <= self.window_tokens
                && (self.model_windows == 0) == (self.peak_input_tokens == 0)
                && match self.model_windows {
                    0 => self.output_tokens.is_none() && self.writing_duration_ms.is_none(),
                    1 => {
                        self.output_tokens
                            .is_some_and(|tokens| tokens <= QA_WRITING_OUTPUT_TOKENS)
                            && self.writing_duration_ms.is_some()
                    }
                    _ => false,
                };
        }
        let max_windows = if request.dialogue.is_some() && request.passages.is_empty() {
            1
        } else {
            request.passages.len() * MAX_WINDOWS_PER_PASSAGE
        };
        (self.window_tokens == QA_CONTEXT_WINDOW_TOKENS
            || (request.dialogue.is_some()
                && QaModelTarget::ALL
                    .iter()
                    .any(|target| self.window_tokens == target.input_tokens())))
            && self.peak_input_tokens <= self.window_tokens
            && (self.model_windows == 0) == (self.peak_input_tokens == 0)
            && usize::from(self.model_windows) <= max_windows
            && self.output_tokens.is_none()
            && self.writing_duration_ms.is_none()
    }
}

/// One immutable authorized passage. IDs identify distinct facts within a snapshot.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct QaPassage {
    pub source_id: String,
    pub text: String,
    /// A supplemental job log excerpt subject to the worker's half-window limit.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub job_log_tail: bool,
    /// Time of the observation, supplied by the same authorized read as its text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_at: Option<String>,
    /// Marks the earlier reading in a same-subject comparison.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub previous_observation: bool,
}

impl QaPassage {
    pub fn new(source_id: String, text: String) -> Self {
        Self {
            source_id,
            text,
            job_log_tail: false,
            observed_at: None,
            previous_observation: false,
        }
    }
}

/// Input prepared by the trusted executor. This is never a client request body.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct QaWorkerRequest {
    pub turn_id: String,
    pub snapshot_id: String,
    pub question: String,
    pub passages: Vec<QaPassage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dialogue: Option<QaWorkerDialogue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<QaWorkerPlan>,
    /// Compact context from the previous verified and relevant exchange.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_exchange: Option<QaDialogueExchange>,
    /// The accepted Thinking record when starting a fresh Writing inference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<QaWorkerThinking>,
}

impl QaWorkerRequest {
    pub fn new(
        turn_id: String,
        snapshot_id: String,
        question: String,
        passages: Vec<QaPassage>,
    ) -> Self {
        Self {
            turn_id,
            snapshot_id,
            question,
            passages,
            dialogue: None,
            plan: None,
            previous_exchange: None,
            thinking: None,
        }
    }

    /// The exact answer from an accepted standalone arithmetic calculation.
    /// Ordinary dialogue plans and historical requests keep their existing behavior.
    #[must_use]
    pub fn calculated_reply(&self) -> Option<String> {
        if self.dialogue.as_ref()?.kind != QaDialogueKind::General {
            return None;
        }
        let thinking = self.thinking.as_ref()?;
        if thinking.turn_id != self.turn_id || thinking.snapshot_id != self.snapshot_id {
            return None;
        }
        self.plan
            .as_ref()?
            .calculated_reply(&self.question, thinking)
    }

    /// Validate identifiers and size limits before work can enter the model.
    pub fn validate(&self) -> io::Result<()> {
        if !opaque_id(&self.turn_id)
            || !opaque_id(&self.snapshot_id)
            || !bounded_text(&self.question, QA_MAX_QUESTION_BYTES)
            || self.passages.len() > QA_MAX_PASSAGES
            || self.dialogue.as_ref().is_some_and(|dialogue| {
                (dialogue.kind.uses_evidence() == self.passages.is_empty())
                    || (dialogue.kind == QaDialogueKind::Contextual
                        && (self.passages.len() > QA_MAX_FINDINGS
                            || self
                                .passages
                                .iter()
                                .map(|p| p.text.split_whitespace().count())
                                .sum::<usize>()
                                > QA_MAX_VISIBLE_WORDS
                            || self.passages.iter().map(|p| p.text.len()).sum::<usize>()
                                > QA_MAX_DIALOGUE_MESSAGE_BYTES))
                    || (dialogue.kind.needs_general_support() && !dialogue.history.is_empty())
                    || dialogue.history.len() > QA_MAX_DIALOGUE_HISTORY
                    || dialogue.history.iter().any(|exchange| {
                        !bounded_text(&exchange.question, QA_MAX_DIALOGUE_MESSAGE_BYTES)
                            || !bounded_text(&exchange.reply, QA_MAX_DIALOGUE_MESSAGE_BYTES)
                    })
            })
            || self.plan.as_ref().is_some_and(|plan| !plan.valid_for(self))
            || self.previous_exchange.as_ref().is_some_and(|exchange| {
                !self
                    .dialogue
                    .as_ref()
                    .is_some_and(|dialogue| dialogue.kind.uses_evidence())
                    || !bounded_text(&exchange.question, QA_MAX_DIALOGUE_MESSAGE_BYTES)
                    || !bounded_text(&exchange.reply, QA_MAX_DIALOGUE_MESSAGE_BYTES)
            })
        {
            return Err(invalid("invalid QA worker request"));
        }
        let mut ids = BTreeSet::new();
        let mut bytes = 0;
        let mut log_count = 0;
        for (index, passage) in self.passages.iter().enumerate() {
            if passage.job_log_tail {
                log_count += 1;
                if index == 0
                    || log_count >= QA_MAX_FINDINGS
                    || self
                        .dialogue
                        .as_ref()
                        .is_none_or(|dialogue| dialogue.kind != QaDialogueKind::Operational)
                    || !valid_dialogue_reply(&passage.text)
                    || self
                        .plan
                        .as_ref()
                        .is_some_and(|plan| plan.required_passages.len() > index)
                {
                    return Err(invalid("invalid supplemental QA job log"));
                }
            } else if log_count != 0 {
                return Err(invalid("QA job logs must follow primary evidence"));
            }
            if !opaque_id(&passage.source_id)
                || !ids.insert(passage.source_id.as_str())
                || !bounded_text(&passage.text, QA_MAX_EVIDENCE_BYTES)
                || (passage.previous_observation && passage.observed_at.is_none())
                || passage.observed_at.as_deref().is_some_and(|time| {
                    time.is_empty()
                        || time.len() > MAX_OBSERVATION_TIME_BYTES
                        || !time
                            .bytes()
                            .all(|byte| byte.is_ascii_digit() || b"-:T.Z+".contains(&byte))
                })
            {
                return Err(invalid("invalid QA evidence passage"));
            }
            bytes += passage.text.len();
            if bytes > QA_MAX_EVIDENCE_BYTES {
                return Err(invalid("QA evidence exceeds its size limit"));
            }
        }
        if let Some(thinking) = &self.thinking {
            thinking.validate_for(self)?;
        }
        Ok(())
    }
}

/// A complete generated decision record, tied to the exact turn and frozen evidence.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct QaWorkerThinking {
    pub turn_id: String,
    pub snapshot_id: String,
    pub text: String,
    pub source_ids: Vec<String>,
    pub thinking_duration_ms: u64,
    pub input_tokens: u16,
    pub output_tokens: u16,
    pub profile: QaInferenceProfile,
}

impl QaWorkerThinking {
    /// Return the fitted input capacity for this validated record.
    #[must_use]
    pub fn input_window_tokens(&self) -> u16 {
        if self.input_tokens <= self.profile.thinking_input_target {
            self.profile.thinking_input_target
        } else {
            self.profile.thinking_input_max
        }
    }

    /// Required observations are always a prefix of the companion-approved passages.
    pub fn sources_for(request: &QaWorkerRequest) -> Vec<String> {
        request
            .plan
            .as_ref()
            .map_or_else(Vec::new, |plan| plan.required_passages.clone())
    }

    /// Complete allowable records, with either the exact observations or their references.
    ///
    /// The decoder chooses a wording over token sequences for these records. Facts and
    /// any next check come from the existing approved plan and evidence.
    pub fn records_for(request: &QaWorkerRequest, detailed: bool) -> Option<[String; 2]> {
        let plan = request.plan.as_ref()?;
        let required = request.passages.get(..plan.required_passages.len())?;
        let evidence = if required.is_empty() {
            String::new()
        } else if detailed {
            let mut facts = String::new();
            for passage in required {
                if !valid_dialogue_reply(&passage.text) {
                    return None;
                }
                facts.push(' ');
                facts.push_str(&passage.text);
                if let Some(time) = passage.observed_at.as_deref() {
                    facts.push_str(" Observed ");
                    facts.push_str(time);
                    facts.push('.');
                }
            }
            facts
        } else if required.len() == 1 {
            " Use the first observation with its recorded scope and time.".to_owned()
        } else {
            format!(
                " Use all {} required observations with their recorded scope and times.",
                required.len()
            )
        };
        let note = &plan.note;
        let alternative = plan.guidance.map_or_else(
            || format!("{THINKING_NOTE_INTRO}{note}{evidence}"),
            |guidance| format!("{note}{evidence} Next check. {}", guidance.text()),
        );
        Some([format!("{note}{evidence}"), alternative])
    }

    /// Verify identity, source coverage, text and reported token bounds before publication.
    pub fn validate_for(&self, request: &QaWorkerRequest) -> io::Result<()> {
        self.profile.validate()?;
        if self.turn_id != request.turn_id
            || self.snapshot_id != request.snapshot_id
            || self.source_ids != Self::sources_for(request)
            || !bounded_text(&self.text, QA_MAX_THINKING_TRACE_BYTES)
            || self.text.chars().any(char::is_control)
            || self.text.contains('\u{fffd}')
            || self.text.contains("<|endoftext|>")
            || contains_prompt_marker(&self.text)
            || !self.text.ends_with(['.', '!', '?'])
            || !(1..=self.profile.thinking_input_max).contains(&self.input_tokens)
            || !(1..=self.profile.trace_max).contains(&self.output_tokens)
        {
            return Err(invalid("invalid QA thinking record"));
        }
        let matches = |detailed| {
            Self::records_for(request, detailed)
                .is_some_and(|records| records.iter().any(|text| text == &self.text))
        };
        let valid_record = if self.output_tokens > self.profile.trace_target {
            (self.source_ids.len() > 1 || request.previous_exchange.is_some()) && matches(true)
        } else {
            matches(true) || matches(false)
        };
        if !valid_record {
            return Err(invalid(
                "QA thinking record does not match the authorized plan",
            ));
        }
        Ok(())
    }
}

/// The approved portion of a retained response plan used by the generator.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct QaWorkerPlan {
    pub focus: String,
    pub note: String,
    /// Required fact IDs in the order they appear at the start of the request passages.
    pub required_passages: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guidance: Option<QaGuidance>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clarification: Option<QaClarification>,
}

impl QaWorkerPlan {
    pub fn new(
        focus: String,
        note: String,
        required_passages: Vec<String>,
        guidance: Option<QaGuidance>,
    ) -> Self {
        Self {
            focus,
            note,
            required_passages,
            guidance,
            clarification: None,
        }
    }

    /// Derive the approved Writing reply from the result committed in Thinking.
    #[must_use]
    pub fn calculated_reply(&self, question: &str, thinking: &QaWorkerThinking) -> Option<String> {
        let calculation = qa_calculation::calculate(question)?;
        let equation = calculation.equation();
        if self.note != equation
            || (thinking.text != equation
                && thinking.text.strip_prefix(THINKING_NOTE_INTRO) != Some(equation.as_str()))
        {
            return None;
        }
        Some(format!("The answer is {}.", calculation.value()))
    }

    fn valid_for(&self, request: &QaWorkerRequest) -> bool {
        let Some(dialogue) = &request.dialogue else {
            return false;
        };
        let valid_mode = match dialogue.kind {
            QaDialogueKind::Operational => {
                !self.required_passages.is_empty() && self.clarification.is_none()
            }
            QaDialogueKind::Contextual => {
                self.required_passages.len() == request.passages.len()
                    && self.guidance.is_none()
                    && self.clarification.is_none()
            }
            QaDialogueKind::Clarification => {
                self.required_passages.is_empty()
                    && self.guidance.is_none()
                    && self.clarification.is_some()
            }
            QaDialogueKind::Greeting
            | QaDialogueKind::Acknowledgement
            | QaDialogueKind::Help
            | QaDialogueKind::General
            | QaDialogueKind::Recall => {
                self.required_passages.is_empty()
                    && self.guidance.is_none()
                    && self.clarification.is_none()
            }
        };
        valid_mode
            && (dialogue.kind == QaDialogueKind::Recall || dialogue.history.is_empty())
            && request.passages.len() <= QA_MAX_FINDINGS
            && self.matches_passages(&request.passages)
            && self.focus.len() <= MAX_PLAN_FOCUS_BYTES
            && !self.focus.chars().any(char::is_control)
            && bounded_text(&self.note, MAX_PLAN_NOTE_BYTES)
            && !self.note.chars().any(char::is_control)
            && !contains_prompt_marker(&self.note)
    }

    fn matches_passages(&self, passages: &[QaPassage]) -> bool {
        self.required_passages.len() <= passages.len()
            && self
                .required_passages
                .iter()
                .zip(passages)
                .all(|(required, passage)| required == &passage.source_id)
    }
}

/// Approved uncited wording for a clarification plan.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum QaClarification {
    Subject,
    Time,
    HistoryUnavailable,
}

impl QaClarification {
    /// Canonical wording understood by packs that predate alternate replies.
    pub const fn text(self) -> &'static str {
        self.approved_replies()[0]
    }

    /// Complete sentences authorized for this clarification.
    pub const fn approved_replies(self) -> [&'static str; 2] {
        match self {
            Self::Subject => [
                "Which workstation subject should I check?",
                "What workstation subject should I check?",
            ],
            Self::Time => [
                "What time range should I check?",
                "Which time range should I check?",
            ],
            Self::HistoryUnavailable => [
                "I could not verify locally recorded observations for that time range.",
                "I could not verify recorded observations for the requested time range.",
            ],
        }
    }
}

/// A displayed suggestion with centrally approved wording. It never identifies a source.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum QaGuidance {
    ReviewActorCatalog,
    ReviewActorSearch,
    CheckIndexProgress,
    ReviewClassifierInference,
    ReviewDatastore,
    CheckResourceUsage,
}

impl QaGuidance {
    pub const fn text(self) -> &'static str {
        match self {
            Self::ReviewActorCatalog => "Open the Actor catalog diagnostic in Workstation Status to review the Seed actors action.",
            Self::ReviewActorSearch => "Review the catalog first, then open the Actor search diagnostic to review the index action.",
            Self::CheckIndexProgress => "Check the indexing progress in Workstation Status before starting another index build.",
            Self::ReviewClassifierInference => "Review Atlas Rust-BERT inference in Workstation Status for the latest verification result.",
            Self::ReviewDatastore => "Open the Datastore diagnostic in Workstation Status for the current connection failure.",
            Self::CheckResourceUsage => "Review resource usage in Workstation Status.",
        }
    }
}

/// A conversational request and at most two earlier exchanges in chronological order.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct QaWorkerDialogue {
    pub kind: QaDialogueKind,
    pub history: Vec<QaDialogueExchange>,
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum QaDialogueKind {
    Greeting,
    Acknowledgement,
    Help,
    Recall,
    Clarification,
    Operational,
    General,
    Contextual,
}

impl QaDialogueKind {
    /// Whether a turn carries authorized source passages.
    pub const fn uses_evidence(self) -> bool {
        matches!(self, Self::Operational | Self::Contextual)
    }

    /// Whether the worker must negotiate the general dialogue capability.
    pub const fn needs_general_support(self) -> bool {
        matches!(self, Self::General | Self::Contextual)
    }
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct QaDialogueExchange {
    pub question: String,
    pub reply: String,
}

pub fn valid_dialogue_reply(reply: &str) -> bool {
    reply.len() <= QA_MAX_DIALOGUE_MESSAGE_BYTES
        && !reply.trim().is_empty()
        && reply.split_whitespace().count() <= QA_MAX_VISIBLE_WORDS
        && !reply.chars().any(char::is_control)
        && !contains_prompt_marker(reply)
}

const PROMPT_MARKERS: [&str; 15] = [
    "earlier user",
    "earlier assistant",
    "current user",
    "approved observations:",
    "inbox groups:",
    "reply:",
    "resolved focus:",
    "response instruction:",
    "approved next step:",
    "approved clarification:",
    "decision record:",
    "new conversation:",
    "question:",
    "options:",
    "choice:",
];

fn contains_prompt_marker(text: &str) -> bool {
    let mut normalized = String::with_capacity(text.len());
    for word in text.split_whitespace() {
        if !normalized.is_empty() {
            normalized.push(' ');
        }
        normalized.push_str(word);
    }
    normalized.make_ascii_lowercase();
    PROMPT_MARKERS
        .iter()
        .any(|marker| normalized.contains(marker))
}

pub const QA_OPERATIONAL_STATUS_INTRODUCTION: &str = "Here is the current status.";
pub const QA_OPERATIONAL_CHECKS_INTRODUCTION: &str = "Here are the current checks.";
pub const QA_OPERATIONAL_OBSERVATIONS_INTRODUCTION: &str = "Here are the recorded observations.";

/// Admit only whole observations and the wording approved by the accepted plan.
pub fn verified_operational_sources<'a>(
    request: &'a QaWorkerRequest,
    reply: &str,
) -> Option<Vec<&'a QaPassage>> {
    verified_operational_reply(&request.passages, reply, request.plan.as_ref())
}

/// Verify complete planned replies and return only the passages that supply citations.
pub fn verified_operational_reply<'a>(
    passages: &'a [QaPassage],
    reply: &str,
    plan: Option<&QaWorkerPlan>,
) -> Option<Vec<&'a QaPassage>> {
    verify_operational(passages, reply, plan, false)
}

/// Resolve the citations that a reply would use against these frozen passages.
pub fn verified_operational_passages<'a>(
    passages: &'a [QaPassage],
    reply: &str,
) -> Option<Vec<&'a QaPassage>> {
    verified_operational_reply(passages, reply, None)
}

/// A streamed draft may expose the verified prefix before all facts and guidance arrive.
pub fn valid_operational_draft(request: &QaWorkerRequest, text: &str) -> bool {
    verify_operational(&request.passages, text, request.plan.as_ref(), true).is_some()
}

fn verify_operational<'a>(
    passages: &'a [QaPassage],
    reply: &str,
    plan: Option<&QaWorkerPlan>,
    draft: bool,
) -> Option<Vec<&'a QaPassage>> {
    if reply != reply.trim() || !valid_dialogue_reply(reply) {
        return None;
    }
    let facts = if let Some(guidance) = plan.and_then(|plan| plan.guidance) {
        match reply
            .strip_suffix(guidance.text())
            .and_then(|text| text.strip_suffix(' '))
        {
            Some(facts) => facts,
            None if draft => reply,
            None => return None,
        }
    } else {
        reply
    };
    let introductions: &[&str] = if plan.is_some() {
        &[QA_OPERATIONAL_OBSERVATIONS_INTRODUCTION]
    } else {
        &[
            QA_OPERATIONAL_STATUS_INTRODUCTION,
            QA_OPERATIONAL_CHECKS_INTRODUCTION,
        ]
    };
    let mut remaining = introductions
        .iter()
        .find_map(|intro| facts.strip_prefix(*intro)?.strip_prefix(' '))
        .unwrap_or(facts);
    let mut selected = Vec::new();
    while !remaining.is_empty() {
        // Prefer an entire multi-sentence passage when a shorter passage shares its prefix.
        let (passage, rest) = passages
            .iter()
            .filter_map(|passage| {
                let rest = remaining.strip_prefix(passage.text.as_str())?;
                let rest = if rest.is_empty() {
                    rest
                } else {
                    rest.strip_prefix(' ')?
                };
                Some((passage, rest))
            })
            .min_by_key(|(_, rest)| rest.len())?;
        if selected.len() == QA_MAX_FINDINGS || selected.contains(&passage) {
            return None;
        }
        selected.push(passage);
        remaining = rest;
    }
    if let Some(plan) = plan {
        if !plan.matches_passages(passages)
            || ((!draft || facts != reply) && selected.len() < plan.required_passages.len())
        {
            return None;
        }
        if !selected
            .iter()
            .copied()
            .eq(passages.iter().take(selected.len()))
        {
            return None;
        }
    }
    (!selected.is_empty()).then_some(selected)
}

/// The last event a worker emits for one request.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum QaWorkerOutcome {
    Answered,
    InsufficientContext,
    InputTooLarge,
    Failed,
    Cancelled,
}

/// An extracted answer or terminal event. Offsets are half-open Unicode scalar positions.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum QaWorkerEvent {
    Delta {
        turn_id: String,
        sequence: u32,
        text: String,
    },
    Finding {
        turn_id: String,
        sequence: u32,
        source_id: String,
        start: u32,
        end: u32,
        text: String,
    },
    Complete {
        turn_id: String,
        sequence: u32,
        outcome: QaWorkerOutcome,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context: Option<QaContextUsage>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply: Option<String>,
    },
}

/// Commands only accepted over an executor-owned pipe or socket.
#[derive(Deserialize, Serialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum QaWorkerCommand {
    Open,
    OpenWithContext,
    OpenWithDialogue,
    OpenWithStreaming,
    Ping,
    Think {
        request: Box<QaWorkerRequest>,
        profile: QaInferenceProfile,
    },
    Ask {
        request: Box<QaWorkerRequest>,
    },
    /// Score one continuation per option label; never generates free text.
    Choose {
        request: Box<QaChoiceRequest>,
    },
    /// Write one short greedy sentence after an already validated choice. Negotiated
    /// together with [`QaWorkerCommand::Choose`].
    Reason {
        request: Box<QaReasonRequest>,
    },
    Shutdown,
}

/// Private framing for handshake, answer events and a confirmed process unload.
#[derive(Deserialize, Serialize)]
#[serde(tag = "reply", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum QaWorkerReply {
    Ready {
        protocol: u16,
        model_revision: String,
    },
    ReadyWithDialogue {
        protocol: u16,
        model_revision: String,
    },
    ReadyWithStreaming {
        protocol: u16,
        model_revision: String,
    },
    ReadyWithStreamingContext {
        protocol: u16,
        model_revision: String,
        window_tokens: u16,
    },
    ReadyWithResponsePlan {
        protocol: u16,
        model_revision: String,
        window_tokens: u16,
    },
    ReadyWithDecodedClarification {
        protocol: u16,
        model_revision: String,
        window_tokens: u16,
    },
    ReadyWithGeneralDialogue {
        protocol: u16,
        model_revision: String,
        window_tokens: u16,
    },
    ReadyWithJobLogContext {
        protocol: u16,
        model_revision: String,
        window_tokens: u16,
    },
    ReadyWithTwoPass {
        protocol: u16,
        model_revision: String,
        position_tokens: u16,
        /// Full checkpoint budgets were negotiated. Omit for the original two-pass host.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        model_position_budgets: bool,
        /// The isolated constrained-choice command was negotiated. Omit when absent.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        choice: bool,
    },
    Thinking {
        turn_id: String,
        snapshot_id: String,
        /// Absent when no complete record fits the authorized input and output limits.
        record: Option<QaWorkerThinking>,
    },
    /// The selected label of a constrained choice, or none when it could not be scored.
    Choice {
        request_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        choice: Option<String>,
        input_tokens: u16,
        /// The first-token logit of each option, in request order. Empty when unscored.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        scores: Vec<f32>,
    },
    /// The short reason written for a choice, or none when nothing was written in budget.
    Reason {
        request_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        output_tokens: u16,
    },
    StartupFailed {
        source: QaWorkerPanicSource,
        line: u32,
        cause: QaWorkerPanicCause,
    },
    Event {
        event: QaWorkerEvent,
    },
    Stopped,
}

/// Fixed diagnostic categories. Source paths and panic messages stay in the model process.
#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum QaWorkerPanicSource {
    TorchUtils,
    TorchTensor,
    TorchOther,
    RustBert,
    Worker,
    Other,
}

impl QaWorkerPanicSource {
    pub fn code(self) -> &'static str {
        match self {
            Self::TorchUtils => "torch_utils",
            Self::TorchTensor => "torch_tensor",
            Self::TorchOther => "torch_other",
            Self::RustBert => "rust_bert",
            Self::Worker => "worker",
            Self::Other => "other",
        }
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum QaWorkerPanicCause {
    Memory,
    Permission,
    Threads,
    Other,
}

impl QaWorkerPanicCause {
    pub fn code(self) -> &'static str {
        match self {
            Self::Memory => "memory",
            Self::Permission => "permission",
            Self::Threads => "threads",
            Self::Other => "other",
        }
    }
}

/// A shared check used before any worker event can enter the durable event log.
#[derive(Default)]
pub struct QaWorkerSequence {
    delta_count: u32,
    draft: String,
    sources: BTreeSet<String>,
    bytes: usize,
    words: usize,
    terminal: bool,
}

impl QaWorkerSequence {
    pub fn next_sequence(&self) -> u32 {
        self.delta_count + self.sources.len() as u32 + 1
    }

    /// Require exactly one ordered stream for the given turn and validate every extracted span.
    pub fn accept(&mut self, request: &QaWorkerRequest, event: &QaWorkerEvent) -> io::Result<bool> {
        if self.terminal {
            return Err(invalid("QA worker sent an event after its terminal result"));
        }
        let expected = self.next_sequence();
        match event {
            QaWorkerEvent::Delta {
                turn_id,
                sequence,
                text,
            } => {
                if turn_id != &request.turn_id
                    || *sequence != expected
                    || request.dialogue.is_none()
                    || !valid_draft_delta(text)
                    || self.delta_count >= QA_MAX_DRAFT_EVENTS
                    || self.draft.len() + text.len() > QA_MAX_DRAFT_BYTES
                {
                    return Err(invalid("QA worker returned an invalid draft delta"));
                }
                let previous_length = self.draft.len();
                self.draft.push_str(text);
                let invalid_draft = if request
                    .dialogue
                    .as_ref()
                    .is_some_and(|dialogue| dialogue.kind == QaDialogueKind::Operational)
                {
                    !valid_operational_draft(request, &self.draft)
                } else {
                    // Whitespace between prompt-role words can span any number of deltas.
                    !valid_uncited_reply(request, &self.draft)
                };
                if invalid_draft {
                    self.draft.truncate(previous_length);
                    return Err(invalid("QA worker returned an invalid draft"));
                }
                self.delta_count += 1;
            }
            QaWorkerEvent::Finding {
                turn_id,
                sequence,
                source_id,
                start,
                end,
                text,
            } => {
                let passage = request.passages.iter().find(|p| &p.source_id == source_id);
                let grounded = request
                    .dialogue
                    .as_ref()
                    .is_some_and(|dialogue| dialogue.kind.uses_evidence());
                let words = self.words + text.split_whitespace().count();
                let bytes = self.bytes + text.len();
                if turn_id != &request.turn_id
                    || (request.dialogue.is_some() && !grounded)
                    || *sequence != expected
                    || self.sources.len() == QA_MAX_FINDINGS
                    || self.sources.contains(source_id)
                    || ((request.plan.is_some()
                        || request
                            .dialogue
                            .as_ref()
                            .is_some_and(|dialogue| dialogue.kind == QaDialogueKind::Contextual))
                        && request
                            .passages
                            .get(self.sources.len())
                            .is_none_or(|approved| &approved.source_id != source_id))
                    || words > QA_MAX_VISIBLE_WORDS
                    || bytes > MAX_ANSWER_BYTES
                    || !passage.is_some_and(|p| {
                        exact_span(&p.text, *start, *end, text)
                            && (!grounded || (*start == 0 && p.text == *text))
                    })
                {
                    return Err(invalid("QA worker returned an invalid evidence span"));
                }
                self.sources.insert(source_id.clone());
                self.bytes = bytes;
                self.words = words;
            }
            QaWorkerEvent::Complete {
                turn_id,
                sequence,
                outcome,
                context,
                reply,
            } => {
                if turn_id != &request.turn_id
                    || *sequence != expected
                    || context.is_some_and(|usage| !usage.is_valid_for(request))
                    || (request.thinking.is_some()
                        && *outcome == QaWorkerOutcome::Answered
                        && context.is_none_or(|usage| usage.output_tokens.is_none_or(|n| n == 0)))
                    || reply.as_deref().is_some_and(|text| {
                        let Some(dialogue) = &request.dialogue else {
                            return true;
                        };
                        *outcome != QaWorkerOutcome::Answered
                            || if dialogue.kind == QaDialogueKind::Operational {
                                !verified_operational_sources(request, text).is_some_and(
                                    |passages| {
                                        passages.len() == self.sources.len()
                                            && passages.iter().all(|passage| {
                                                self.sources.contains(&passage.source_id)
                                            })
                                    },
                                )
                            } else {
                                !valid_uncited_reply(request, text)
                                    || (dialogue.kind == QaDialogueKind::Contextual
                                        && self.sources.len() != request.passages.len())
                            }
                    })
                    || (*outcome == QaWorkerOutcome::Answered
                        && reply.is_none()
                        && (request.dialogue.is_some() || self.sources.is_empty()))
                    || (*outcome == QaWorkerOutcome::InsufficientContext
                        && !self.sources.is_empty())
                    || (*outcome == QaWorkerOutcome::InputTooLarge
                        && ((request.plan.is_none()
                            && !request
                                .dialogue
                                .as_ref()
                                .is_some_and(|dialogue| dialogue.kind.needs_general_support()))
                            || !self.sources.is_empty()
                            || !self.draft.is_empty()
                            || context.is_none_or(|usage| usage.model_windows != 0)))
                {
                    return Err(invalid("QA worker returned an invalid terminal result"));
                }
                self.terminal = true;
            }
        }
        Ok(self.terminal)
    }
}

/// The exact ranked notification facts supplied by the desktop for this turn.
pub fn reported_inbox_summary(plan: &QaWorkerPlan) -> Option<&str> {
    plan.focus
        .strip_prefix(QA_REPORTED_INBOX_PREFIX)
        .map(str::trim)
}

/// Clarifications and reported Inbox data retain their approved wording.
pub fn valid_uncited_reply(request: &QaWorkerRequest, text: &str) -> bool {
    valid_dialogue_reply(text)
        && request.plan.as_ref().is_none_or(|plan| {
            if let Some(summary) = reported_inbox_summary(plan) {
                return text == summary;
            }
            if let Some(clarification) = plan.clarification {
                return clarification.approved_replies().contains(&text);
            }
            let note = plan.note.to_ascii_lowercase();
            let text = text.trim().to_ascii_lowercase();
            !text.contains(&note) && !note.starts_with(&text)
        })
}

pub fn exact_span(passage: &str, start: u32, end: u32, text: &str) -> bool {
    let Some(length) = end.checked_sub(start).filter(|length| *length > 0) else {
        return false;
    };
    !text.trim().is_empty()
        && text.chars().count() == length as usize
        && passage
            .chars()
            .skip(start as usize)
            .take(length as usize)
            .eq(text.chars())
}

/// Reject overlarge frames before allocating their payload.
pub fn qa_frame_len(header: [u8; 4]) -> io::Result<usize> {
    let len = u32::from_be_bytes(header) as usize;
    if !(1..=QA_MAX_FRAME_BYTES).contains(&len) {
        return Err(invalid("invalid QA worker frame size"));
    }
    Ok(len)
}

/// An isolated constrained choice, separate from Inbox turns and their evidence.
///
/// The worker reads `prompt` and scores the first token of `"{prompt} {option}"` for each
/// option label, returning the best label. The prompt is plain data built by the caller.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct QaChoiceRequest {
    pub request_id: String,
    pub prompt: String,
    pub options: Vec<String>,
}

impl QaChoiceRequest {
    #[must_use]
    pub fn new(request_id: String, prompt: String, options: Vec<String>) -> Self {
        Self {
            request_id,
            prompt,
            options,
        }
    }

    /// Validate identifiers, size and labels before work can enter the model.
    pub fn validate(&self) -> io::Result<()> {
        let mut seen = BTreeSet::new();
        if !opaque_id(&self.request_id)
            || !bounded_text(&self.prompt, QA_MAX_CHOICE_PROMPT_BYTES)
            || self.prompt.ends_with(char::is_whitespace)
            || !(2..=QA_MAX_CHOICE_OPTIONS).contains(&self.options.len())
            || self.options.iter().any(|option| {
                option.is_empty()
                    || option.len() > 8
                    || !option.bytes().all(|byte| byte.is_ascii_alphanumeric())
                    || !seen.insert(option.as_str())
            })
        {
            return Err(invalid("invalid QA choice request"));
        }
        Ok(())
    }

    /// Whether a returned label is one of this request's options.
    #[must_use]
    pub fn accepts(&self, choice: &str) -> bool {
        self.options.iter().any(|option| option == choice)
    }
}

/// A constrained choice's answer: the label and the score of every option.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct QaChoiceAnswer {
    pub choice: Option<String>,
    /// First-token logits in request option order; empty when the worker did not score.
    pub scores: Vec<f32>,
    /// Prompt tokens as the worker's tokenizer counted them (0 when unscored).
    pub input_tokens: u16,
    /// The model's context limit in positions (0 when unknown).
    pub position_tokens: u16,
}

/// One short reason for an already validated choice. The choice never depends on it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct QaReasonRequest {
    pub request_id: String,
    /// The choice prompt, the chosen label and the reason cue, as plain data.
    pub prompt: String,
    pub max_tokens: u16,
    /// Worker-side budget; generation stops at it and returns what it has.
    pub budget_ms: u32,
}

impl QaReasonRequest {
    #[must_use]
    pub fn new(request_id: String, prompt: String) -> Self {
        Self {
            request_id,
            prompt,
            max_tokens: QA_MAX_REASON_TOKENS,
            budget_ms: QA_MAX_REASON_BUDGET_MS,
        }
    }

    /// Validate identifiers, size and budgets before work can enter the model.
    pub fn validate(&self) -> io::Result<()> {
        if !opaque_id(&self.request_id)
            || !bounded_text(&self.prompt, QA_MAX_REASON_PROMPT_BYTES)
            || self.prompt.ends_with(char::is_whitespace)
            || !(1..=QA_MAX_REASON_TOKENS).contains(&self.max_tokens)
            || !(1..=QA_MAX_REASON_BUDGET_MS).contains(&self.budget_ms)
        {
            return Err(invalid("invalid QA reason request"));
        }
        Ok(())
    }
}

/// Plain one-line reason text: control and markup characters dropped, whitespace
/// collapsed, cut after the first sentence and at [`QA_MAX_REASON_BYTES`].
#[must_use]
pub fn qa_plain_reason(text: &str) -> Option<String> {
    let mut out = String::new();
    for word in text
        .split_whitespace()
        .map(|word| {
            word.chars()
                .filter(|c| !c.is_control() && !matches!(c, '<' | '>' | '`' | '*' | '#' | '|'))
                .collect::<String>()
        })
        .filter(|word| !word.is_empty())
    {
        if out.len() + word.len() + 1 > QA_MAX_REASON_BYTES {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&word);
        if word.ends_with(['.', '!', '?']) {
            break;
        }
    }
    (!out.is_empty()).then_some(out)
}

fn opaque_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_OPAQUE_ID_BYTES
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

fn bounded_text(text: &str, max: usize) -> bool {
    text.len() <= max
        && !text.trim().is_empty()
        && !text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_pass_profile_enforces_independent_caps_and_physical_limits() {
        let defaults = QaInferenceProfile::default();
        assert_eq!(defaults.thinking_input_target, 512);
        assert_eq!(defaults.writing_input_target, 512);
        assert_eq!(defaults.thinking_input_max, 800);
        assert_eq!(defaults.writing_input_max, 800);
        assert_eq!(defaults.trace_target, 64);
        assert_eq!(defaults.trace_max, 96);
        assert!(defaults.thinking_input_max + defaults.trace_max < QA_GPT2_POSITIONS);
        assert!(defaults.writing_input_max + QA_WRITING_OUTPUT_TOKENS < QA_GPT2_POSITIONS);
        defaults.validate().unwrap();

        let independent: QaInferenceProfile = serde_json::from_value(serde_json::json!({
            "thinking_input_target": 360,
            "writing_input_target": 440,
            "trace_target": 52,
        }))
        .unwrap();
        independent.validate().unwrap();
        for impossible in [
            QaInferenceProfile {
                writing_input_target: 801,
                ..defaults
            },
            QaInferenceProfile {
                thinking_input_max: 1_024,
                ..defaults
            },
            QaInferenceProfile {
                trace_target: 97,
                ..defaults
            },
            QaInferenceProfile {
                trace_max: 0,
                ..defaults
            },
        ] {
            assert!(
                impossible.validate().is_err(),
                "{impossible:?} should be rejected"
            );
        }
    }

    #[test]
    fn full_windows_reserve_each_pass_on_the_verified_checkpoint() {
        for target in [QaModelTarget::Gpt2Small, QaModelTarget::Gpt2Medium] {
            let profile = QaInferenceProfile::for_model(target).unwrap();
            let positions = target.position_tokens().unwrap();
            assert_eq!(positions, 1_024);
            assert_eq!(profile.thinking_input_max, 928);
            assert_eq!(profile.writing_input_max, 896);
            assert_eq!(profile.thinking_input_max + profile.trace_max, positions);
            assert_eq!(
                profile.writing_input_max + target.output_tokens(),
                positions
            );
            assert_eq!(profile.thinking_input_target, 512);
            assert_eq!(profile.writing_input_target, 512);
            assert!(profile.validate_for_model(target).is_ok());
            assert!(profile.validate_legacy().is_err());
            let larger = [
                QaInferenceProfile {
                    thinking_input_max: profile.thinking_input_max + 1,
                    ..profile
                },
                QaInferenceProfile {
                    writing_input_max: profile.writing_input_max + 1,
                    ..profile
                },
            ];
            for invalid in larger {
                assert!(invalid.validate_for_model(target).is_err());
            }
        }
        assert!(QaInferenceProfile::default().validate_legacy().is_ok());
        assert!(QaInferenceProfile::for_model(QaModelTarget::FlanT5Small).is_err());
    }

    #[test]
    fn writing_usage_accepts_every_reserved_position_at_the_full_window() {
        let target = QaModelTarget::Gpt2Small;
        let profile = QaInferenceProfile::for_model(target).unwrap();
        let mut request = QaWorkerRequest::new(
            "turn".into(),
            "snapshot".into(),
            "Hello.".into(),
            Vec::new(),
        );
        request.dialogue = Some(QaWorkerDialogue {
            kind: QaDialogueKind::Greeting,
            history: Vec::new(),
        });
        request.plan = Some(QaWorkerPlan::new(
            String::new(),
            "Greet briefly.".into(),
            Vec::new(),
            None,
        ));
        request.thinking = Some(QaWorkerThinking {
            turn_id: request.turn_id.clone(),
            snapshot_id: request.snapshot_id.clone(),
            text: "Greet briefly.".into(),
            source_ids: Vec::new(),
            thinking_duration_ms: 1,
            input_tokens: 48,
            output_tokens: 4,
            profile,
        });
        request.validate().unwrap();
        let window = profile.writing_input_max;
        let full =
            QaContextUsage::new(window, window, 1).with_writing_metrics(target.output_tokens(), 1);
        assert!(full.is_valid_for(&request));
        let over = full.with_writing_metrics(target.output_tokens() + 1, 1);
        assert!(!over.is_valid_for(&request));
    }

    #[test]
    fn legacy_ready_receipt_omits_the_position_budget_capability() {
        let wire = serde_json::json!({
            "reply": "ready_with_two_pass",
            "protocol": QA_WORKER_PROTOCOL,
            "model_revision": QaModelTarget::Gpt2Small.revision(),
            "position_tokens": QA_GPT2_POSITIONS,
        });
        let reply: QaWorkerReply = serde_json::from_value(wire.clone()).unwrap();
        assert!(matches!(
            &reply,
            QaWorkerReply::ReadyWithTwoPass {
                model_position_budgets: false,
                choice: false,
                ..
            }
        ));
        assert_eq!(serde_json::to_value(reply).unwrap(), wire);
    }

    #[test]
    fn choice_requests_are_bounded_and_only_accept_their_own_labels() {
        let options = || (1..=4).map(|n| n.to_string()).collect::<Vec<_>>();
        let request = QaChoiceRequest::new("bbk_7_2".into(), "Best plan number:".into(), options());
        request.validate().unwrap();
        assert!(request.accepts("3"));
        assert!(!request.accepts("7"));
        let mut duplicate = request.clone();
        duplicate.options.push("1".into());
        assert!(duplicate.validate().is_err());
        let mut trailing = request.clone();
        trailing.prompt.push(' ');
        assert!(trailing.validate().is_err());
        let mut long = request.clone();
        long.prompt = "x".repeat(QA_MAX_CHOICE_PROMPT_BYTES + 1);
        assert!(long.validate().is_err());
        let mut one = request;
        one.options.truncate(1);
        assert!(one.validate().is_err());
        let wire = serde_json::json!({"command": "choose", "request": {
            "request_id": "bbk_7_2", "prompt": "Best plan number:", "options": ["1", "2"]}});
        assert!(matches!(
            serde_json::from_value::<QaWorkerCommand>(wire).unwrap(),
            QaWorkerCommand::Choose { .. }
        ));
        let reply = serde_json::json!({"reply": "choice", "request_id": "bbk_7_2",
            "choice": "2", "input_tokens": 40});
        assert!(matches!(
            serde_json::from_value::<QaWorkerReply>(reply).unwrap(),
            QaWorkerReply::Choice {
                choice: Some(_),
                ..
            }
        ));
        let scored = serde_json::json!({"reply": "choice", "request_id": "bbk_7_2",
            "choice": "2", "input_tokens": 40, "scores": [1.5, 2.25]});
        assert!(matches!(
            serde_json::from_value::<QaWorkerReply>(scored).unwrap(),
            QaWorkerReply::Choice { scores, .. } if scores == [1.5, 2.25]
        ));
    }

    #[test]
    fn reason_requests_are_bounded_and_reason_text_is_plain_one_sentence() {
        let request =
            QaReasonRequest::new("D9_2".into(), "Best plan number: 2\nReason for C2:".into());
        request.validate().unwrap();
        let mut long = request.clone();
        long.max_tokens = QA_MAX_REASON_TOKENS + 1;
        assert!(long.validate().is_err());
        let mut slow = request.clone();
        slow.budget_ms = QA_MAX_REASON_BUDGET_MS + 1;
        assert!(slow.validate().is_err());
        let mut big = request.clone();
        big.prompt = "x".repeat(QA_MAX_REASON_PROMPT_BYTES + 1);
        assert!(big.validate().is_err());
        let wire = serde_json::json!({"command": "reason", "request": {"request_id": "D9_2",
            "prompt": "Reason for C2:", "max_tokens": 40, "budget_ms": 2000}});
        assert!(matches!(
            serde_json::from_value::<QaWorkerCommand>(wire).unwrap(),
            QaWorkerCommand::Reason { .. }
        ));
        assert_eq!(
            qa_plain_reason(" It <b>hits</b>\tthe   Knight.\u{7} Then more.").as_deref(),
            Some("It bhits/b the Knight.")
        );
        assert_eq!(qa_plain_reason(" \n<>` "), None);
        assert!(qa_plain_reason(&"word ".repeat(200)).unwrap().len() <= QA_MAX_REASON_BYTES);
    }

    #[test]
    fn arithmetic_writing_uses_the_exact_accepted_thinking_result() {
        let mut request = QaWorkerRequest::new(
            "turn".into(),
            "snapshot".into(),
            "what is 5 * 5?".into(),
            Vec::new(),
        );
        request.dialogue = Some(QaWorkerDialogue {
            kind: QaDialogueKind::General,
            history: Vec::new(),
        });
        request.plan = Some(QaWorkerPlan::new(
            String::new(),
            "5 * 5 = 25.".into(),
            Vec::new(),
            None,
        ));
        assert_eq!(request.calculated_reply(), None, "wait for Thinking");

        for text in QaWorkerThinking::records_for(&request, false).unwrap() {
            request.thinking = Some(QaWorkerThinking {
                turn_id: request.turn_id.clone(),
                snapshot_id: request.snapshot_id.clone(),
                text,
                source_ids: Vec::new(),
                thinking_duration_ms: 100,
                input_tokens: 80,
                output_tokens: 12,
                profile: QaInferenceProfile::default(),
            });
            request.validate().unwrap();
            assert_eq!(
                request.calculated_reply().as_deref(),
                Some("The answer is 25.")
            );
        }
        request.thinking.as_mut().unwrap().text = "5 * 5 = 20.".into();
        assert!(request.validate().is_err());
        assert_eq!(request.calculated_reply(), None);
    }

    #[test]
    fn accepted_thinking_record_binds_scope_time_facts_and_profile() {
        let current = QaPassage::new("current".into(), "Actor search is unavailable.".into());
        let mut earlier = QaPassage::new(
            "earlier".into(),
            "The previous reading was also unavailable.".into(),
        );
        earlier.observed_at = Some("2026-11-28T15:00:00Z".into());
        earlier.previous_observation = true;
        let mut request = QaWorkerRequest::new(
            "turn".into(),
            "snapshot".into(),
            "And now?".into(),
            vec![current, earlier],
        );
        let old_wire = serde_json::to_value(&request).unwrap();
        assert!(old_wire.get("thinking").is_none());
        assert!(old_wire.get("previous_exchange").is_none());
        request.dialogue = Some(QaWorkerDialogue {
            kind: QaDialogueKind::Operational,
            history: Vec::new(),
        });
        request.plan = Some(QaWorkerPlan::new(
            "Actor search".into(),
            "Compare the earlier and current observations.".into(),
            vec!["current".into(), "earlier".into()],
            None,
        ));
        let [text, _] = QaWorkerThinking::records_for(&request, true).unwrap();
        assert!(text.contains("previous reading was also unavailable"));
        assert!(text.contains("2026-11-28T15:00:00Z"));
        let record = QaWorkerThinking {
            turn_id: request.turn_id.clone(),
            snapshot_id: request.snapshot_id.clone(),
            text,
            source_ids: QaWorkerThinking::sources_for(&request),
            thinking_duration_ms: 1_400,
            input_tokens: 760,
            output_tokens: 82,
            profile: QaInferenceProfile::default(),
        };
        assert_eq!(record.input_window_tokens(), 800);
        let mut custom = QaWorkerThinking {
            profile: QaInferenceProfile {
                thinking_input_target: 360,
                thinking_input_max: 640,
                ..record.profile
            },
            input_tokens: 361,
            ..record.clone()
        };
        custom.validate_for(&request).unwrap();
        assert_eq!(custom.input_window_tokens(), 640);
        custom.input_tokens = 360;
        custom.validate_for(&request).unwrap();
        assert_eq!(custom.input_window_tokens(), 360);
        request.thinking = Some(record.clone());
        request.validate().unwrap();
        for invalid in [
            QaWorkerThinking {
                snapshot_id: "stale".into(),
                ..record.clone()
            },
            QaWorkerThinking {
                source_ids: vec!["current".into()],
                ..record.clone()
            },
            QaWorkerThinking {
                text: "Indexing made actor search unavailable.".into(),
                ..record.clone()
            },
            QaWorkerThinking {
                output_tokens: 97,
                ..record.clone()
            },
            QaWorkerThinking {
                input_tokens: 801,
                ..record.clone()
            },
        ] {
            assert!(invalid.validate_for(&request).is_err());
        }
        let compact = QaWorkerThinking::records_for(&request, false).unwrap();
        assert!(
            QaWorkerThinking {
                text: compact[0].clone(),
                ..record
            }
            .validate_for(&request)
            .is_err(),
            "a compact reference-only record cannot consume the expanded trace budget"
        );
    }

    #[test]
    fn planned_reply_preserves_fact_order_and_separates_guidance_from_citations() {
        let mut request = QaWorkerRequest::new(
            "turn".into(),
            "snapshot".into(),
            "Why was indexing paused?".into(),
            vec![
                QaPassage::new("prior".into(), "The index pause was recorded.".into()),
                QaPassage::new("current".into(), "Actor search is ready.".into()),
            ],
        );
        request.dialogue = Some(QaWorkerDialogue {
            kind: QaDialogueKind::Operational,
            history: Vec::new(),
        });
        assert!(serde_json::to_value(&request)
            .unwrap()
            .get("plan")
            .is_none());
        request.plan = Some(QaWorkerPlan::new(
            "actor search; historical and current observations".into(),
            "Explain the recorded pause and the current state, then offer the resource check."
                .into(),
            vec!["prior".into(), "current".into()],
            Some(QaGuidance::CheckResourceUsage),
        ));
        request.validate().unwrap();

        let guidance = QaGuidance::CheckResourceUsage.text();
        let reply = format!("The index pause was recorded. Actor search is ready. {guidance}");
        let sources = verified_operational_sources(&request, &reply).unwrap();
        assert!(sources.iter().copied().eq(request.passages.iter()));
        assert!(valid_operational_draft(
            &request,
            "The index pause was recorded."
        ));
        for unexpected in [
            "The index pause was recorded. Actor search is ready.".to_owned(),
            format!("The index pause was recorded. {guidance}"),
            format!("Actor search is ready. The index pause was recorded. {guidance}"),
            format!("The index pause was observed. Actor search is ready. {guidance}"),
            reply + " Restart the index.",
        ] {
            assert!(verified_operational_sources(&request, &unexpected).is_none());
        }
        request.plan.as_mut().unwrap().required_passages[0] = "forged".into();
        assert!(request.validate().is_err());
    }

    #[test]
    fn planned_clarification_accepts_only_its_approved_uncited_sentences() {
        let mut request = QaWorkerRequest::new(
            "turn".into(),
            "snapshot".into(),
            "The one from before.".into(),
            Vec::new(),
        );
        request.dialogue = Some(QaWorkerDialogue {
            kind: QaDialogueKind::Clarification,
            history: Vec::new(),
        });
        let mut plan = QaWorkerPlan::new(
            "unresolved time range".into(),
            "Ask for the missing time range.".into(),
            Vec::new(),
            None,
        );
        plan.clarification = Some(QaClarification::Time);
        request.plan = Some(plan);
        request.validate().unwrap();

        let overflow = QaWorkerEvent::Complete {
            turn_id: "turn".into(),
            sequence: 1,
            outcome: QaWorkerOutcome::InputTooLarge,
            context: Some(QaContextUsage::new(512, 0, 0)),
            reply: None,
        };
        assert!(QaWorkerSequence::default()
            .accept(&request, &overflow)
            .unwrap());
        let mut legacy = request.clone();
        legacy.plan = None;
        assert!(QaWorkerSequence::default()
            .accept(&legacy, &overflow)
            .is_err());

        let result = |reply: &str| QaWorkerEvent::Complete {
            turn_id: "turn".into(),
            sequence: 1,
            outcome: QaWorkerOutcome::Answered,
            context: Some(QaContextUsage::new(512, 120, 1)),
            reply: Some(reply.to_owned()),
        };
        assert!(QaWorkerSequence::default()
            .accept(&request, &result("Ask for the missing time range."))
            .is_err());
        assert!(QaWorkerSequence::default()
            .accept(&request, &result(QaClarification::Subject.text()))
            .is_err());
        for reply in QaClarification::Time.approved_replies() {
            assert!(QaWorkerSequence::default()
                .accept(&request, &result(reply))
                .unwrap());
        }
    }

    #[test]
    fn contextual_prose_requires_ordered_exact_input_observations() {
        let mut request = QaWorkerRequest::new(
            "turn".into(),
            "snapshot".into(),
            "Is the index ready, and what does indexing do?".into(),
            vec![QaPassage::new(
                "index".into(),
                "Search indexing is paused.".into(),
            )],
        );
        request.dialogue = Some(QaWorkerDialogue {
            kind: QaDialogueKind::Contextual,
            history: Vec::new(),
        });
        request.validate().unwrap();
        let reply = |sequence| QaWorkerEvent::Complete {
            turn_id: request.turn_id.clone(),
            sequence,
            outcome: QaWorkerOutcome::Answered,
            context: Some(QaContextUsage::new(512, 92, 1)),
            reply: Some("An index helps search find records faster.".into()),
        };
        let finding = |end, text: &str| QaWorkerEvent::Finding {
            turn_id: request.turn_id.clone(),
            sequence: 1,
            source_id: "index".into(),
            start: 0,
            end,
            text: text.into(),
        };
        let mut sequence = QaWorkerSequence::default();
        assert!(sequence.accept(&request, &reply(1)).is_err());
        assert!(sequence
            .accept(&request, &finding(15, "Search indexing"))
            .is_err());
        let text = &request.passages[0].text;
        assert!(!sequence
            .accept(&request, &finding(text.chars().count() as u32, text))
            .unwrap());
        assert!(sequence.accept(&request, &reply(2)).unwrap());
    }

    #[test]
    fn conversational_plans_keep_notes_private_and_only_recall_can_read_history() {
        let mut request = QaWorkerRequest::new(
            "turn".into(),
            "snapshot".into(),
            "What did I ask?".into(),
            Vec::new(),
        );
        let exchange = QaDialogueExchange {
            question: "What is the workstation status?".into(),
            reply: "The gateway is ready.".into(),
        };
        request.dialogue = Some(QaWorkerDialogue {
            kind: QaDialogueKind::Recall,
            history: vec![exchange.clone(); QA_MAX_DIALOGUE_HISTORY],
        });
        let note = "Answer from the authorized earlier exchanges.";
        request.plan = Some(QaWorkerPlan::new(
            String::new(),
            note.into(),
            Vec::new(),
            None,
        ));
        request.validate().unwrap();
        assert!(valid_uncited_reply(
            &request,
            "You asked about workstation status."
        ));
        assert!(!valid_uncited_reply(&request, "Answer from"));
        assert!(!valid_uncited_reply(
            &request,
            &format!("Hello. {}", note.to_ascii_uppercase())
        ));

        let dialogue = request.dialogue.as_mut().unwrap();
        dialogue.history.push(exchange);
        assert!(request.validate().is_err());
        let dialogue = request.dialogue.as_mut().unwrap();
        dialogue.history.pop();
        dialogue.kind = QaDialogueKind::Help;
        assert!(request.validate().is_err());
        request.dialogue.as_mut().unwrap().history.clear();
        request.validate().unwrap();
    }

    #[test]
    fn rejects_prompt_roles_in_final_and_streamed_conversation() {
        assert!(valid_dialogue_reply("Hi! How can I help?"));
        for reply in [
            "Earlier user: summarize the workstation",
            "Hi! Earlier  user: summarize the workstation",
            "Earlier\tuser: summarize the workstation",
            "Earlier\nuser: summarize the workstation",
            "Hi! EARLIER ASSISTANT: all checks passed.",
            "Current user: Hi!",
            "Approved observations: Ready.",
            "Response\u{00a0}instruction: Explain the pause.",
            "Approved clarification: Which one?",
            "Resolved focus: jobs",
            "Reply: Hello there.",
        ] {
            assert!(!valid_dialogue_reply(reply), "{reply}");
            assert!(contains_prompt_marker(reply), "{reply}");
        }

        let mut request =
            QaWorkerRequest::new("turn".into(), "snapshot".into(), "Hi!".into(), vec![]);
        request.dialogue = Some(QaWorkerDialogue {
            kind: QaDialogueKind::Greeting,
            history: vec![],
        });
        let mut sequence = QaWorkerSequence::default();
        let delta = |sequence, text: &str| QaWorkerEvent::Delta {
            turn_id: request.turn_id.clone(),
            sequence,
            text: text.into(),
        };
        assert!(sequence.accept(&request, &delta(1, "Hi! Earlier")).is_ok());
        assert!(sequence
            .accept(&request, &delta(2, " user: summarize the workstation"))
            .is_err());
        assert!(sequence
            .accept(&request, &delta(2, " today is a greeting."))
            .is_ok());

        let mut sequence = QaWorkerSequence::default();
        assert!(sequence
            .accept(&request, &delta(1, "Hi! ☕é! Approved observa"))
            .is_ok());
        assert!(sequence
            .accept(&request, &delta(2, "tions: Ready."))
            .is_err());

        let mut sequence = QaWorkerSequence::default();
        assert!(sequence
            .accept(
                &request,
                &delta(1, &format!("Hi! Earlier{}", " ".repeat(40)))
            )
            .is_ok());
        assert!(sequence.accept(&request, &delta(2, "user: text")).is_err());
        assert!(sequence.accept(&request, &delta(2, "in the day.")).is_ok());
    }

    #[test]
    fn conversational_drafts_enforce_cumulative_reply_bounds() {
        let mut request =
            QaWorkerRequest::new("turn".into(), "snapshot".into(), "Hi!".into(), vec![]);
        request.dialogue = Some(QaWorkerDialogue {
            kind: QaDialogueKind::Greeting,
            history: vec![],
        });
        let delta = |sequence, text: &str| QaWorkerEvent::Delta {
            turn_id: request.turn_id.clone(),
            sequence,
            text: text.into(),
        };
        let mut sequence = QaWorkerSequence::default();
        let words = "hi ".repeat(QA_MAX_VISIBLE_WORDS);
        assert!(sequence
            .accept(&request, &delta(1, words.trim_end()))
            .is_ok());
        assert!(sequence.accept(&request, &delta(2, " more")).is_err());
        for separator in ["\n", "\t", "\r"] {
            assert!(!valid_draft_delta(separator));
            assert!(sequence.accept(&request, &delta(2, separator)).is_err());
        }
        assert!(sequence.accept(&request, &delta(2, "!")).is_ok());

        let mut sequence = QaWorkerSequence::default();
        let maximum = "é".repeat(QA_MAX_DIALOGUE_MESSAGE_BYTES / 2);
        assert!(sequence.accept(&request, &delta(1, &maximum)).is_ok());
        assert!(sequence.accept(&request, &delta(2, "!")).is_err());
    }

    #[test]
    fn rejects_unknown_context_receipt_fields() {
        assert!(serde_json::from_str::<QaContextUsage>(
            r#"{"window_tokens":256,"peak_input_tokens":3,"model_windows":1,"extra":true}"#
        )
        .is_err());
    }

    #[test]
    fn unicode_spans_are_exact_and_half_open() {
        let passage = "État du café: prêt ☕";
        assert!(exact_span(passage, 14, 18, "prêt"));
        assert!(!exact_span(passage, 15, 19, "prêt"));
        assert!(!exact_span(passage, 14, 80, "prêt"));
        assert!(!exact_span("ab", 1, 3, "b"));
    }

    #[test]
    fn rejects_foreign_replayed_and_nonterminal_event_sequences() {
        let request = QaWorkerRequest::new(
            "turn-a".into(),
            "snapshot-a".into(),
            "What is the state of actor search?".into(),
            vec![QaPassage::new(
                "check-a".into(),
                "Actor search is ready.".into(),
            )],
        );
        let event = QaWorkerEvent::Finding {
            turn_id: "turn-a".into(),
            sequence: 1,
            source_id: "check-a".into(),
            start: 16,
            end: 21,
            text: "ready".into(),
        };
        let mut sequence = QaWorkerSequence::default();
        assert!(!sequence.accept(&request, &event).unwrap());
        assert!(sequence.accept(&request, &event).is_err());
        let foreign = QaWorkerEvent::Complete {
            turn_id: "turn-b".into(),
            sequence: 2,
            outcome: QaWorkerOutcome::Answered,
            context: None,
            reply: None,
        };
        assert!(sequence.accept(&request, &foreign).is_err());
        let oversized_context = QaWorkerEvent::Complete {
            turn_id: request.turn_id.clone(),
            sequence: 2,
            outcome: QaWorkerOutcome::Answered,
            context: Some(QaContextUsage::new(256, 257, 1)),
            reply: None,
        };
        assert!(sequence.accept(&request, &oversized_context).is_err());
        let terminal = QaWorkerEvent::Complete {
            turn_id: request.turn_id.clone(),
            sequence: 2,
            outcome: QaWorkerOutcome::Answered,
            context: Some(QaContextUsage::new(256, 18, 1)),
            reply: None,
        };
        assert!(sequence.accept(&request, &terminal).unwrap());
        assert!(sequence.accept(&request, &terminal).is_err());
    }

    #[test]
    fn only_dialogue_requests_accept_a_bounded_generated_reply() {
        let mut request =
            QaWorkerRequest::new("turn".into(), "snapshot".into(), "Hi".into(), vec![]);
        let event = QaWorkerEvent::Complete {
            turn_id: request.turn_id.clone(),
            sequence: 1,
            outcome: QaWorkerOutcome::Answered,
            context: Some(QaContextUsage::new(QA_CONTEXT_WINDOW_TOKENS, 80, 1)),
            reply: Some("Hello! How can I help?".into()),
        };
        assert!(QaWorkerSequence::default()
            .accept(&request, &event)
            .is_err());
        let earlier = QaDialogueExchange {
            question: "What can you check?".into(),
            reply: "Workstation status.".into(),
        };
        request.dialogue = Some(QaWorkerDialogue {
            kind: QaDialogueKind::Greeting,
            history: vec![earlier.clone(); QA_MAX_DIALOGUE_HISTORY],
        });
        assert!(request.validate().is_ok());
        assert!(QaWorkerSequence::default()
            .accept(&request, &event)
            .unwrap());
        for target in [QaModelTarget::Gpt2Small, QaModelTarget::Gpt2Medium] {
            let budget = target.input_tokens();
            assert_eq!(budget, 896);
            assert_eq!(budget + target.output_tokens(), 1024);
            assert!(QaContextUsage::new(budget, budget, 1).is_valid_for(&request));
            assert!(!QaContextUsage::new(budget, budget + 1, 1).is_valid_for(&request));
        }
        request.dialogue.as_mut().unwrap().history.push(earlier);
        assert!(request.validate().is_err());
    }

    #[test]
    fn operational_replies_require_complete_observed_facts() {
        let request = QaWorkerRequest::new(
            "turn".into(),
            "snapshot".into(),
            "Summarize status".into(),
            vec![QaPassage::new("cpu".into(), "CPU usage is 25.5%.".into())],
        );
        let sources = verified_operational_sources(
            &request,
            "Here is the current status. CPU usage is 25.5%.",
        )
        .unwrap();
        assert_eq!(sources[0].source_id, "cpu");
        for reply in [
            "CPU usage is 26.5%.",
            "CPU usage is 25.5% and all jobs completed.",
            "CPU usage is 25.5%. All jobs completed.",
            "CPU usage is 25.5%. Indexing failed because the disk was full.",
            "CPU usage is 25.5%. Open https://example.invalid for the job.",
            "CPU usage is 25.5%..",
            "CPU usage is 25.5%",
            "Here is the current status.",
            "Here is the current status. Here are the current checks. CPU usage is 25.5%.",
        ] {
            assert!(verified_operational_sources(&request, reply).is_none());
        }
    }

    #[test]
    fn operational_citations_preserve_complete_passages_with_shared_explanations() {
        let passages = [
            QaPassage::new(
                "brain".into(),
                "Brain service readiness is unknown. No status owner is configured.".into(),
            ),
            QaPassage::new(
                "jobs".into(),
                "Jobs service readiness is unknown. No status owner is configured.".into(),
            ),
            QaPassage::new("gateway".into(), "Gateway is ready.".into()),
            QaPassage::new(
                "seed".into(),
                "Actor catalog is not ready. No completed seed was verified.".into(),
            ),
        ];

        let reply = format!(
            "{QA_OPERATIONAL_CHECKS_INTRODUCTION} {} {}",
            passages[1].text, passages[0].text
        );
        let sources = verified_operational_passages(&passages, &reply).unwrap();
        let source_ids: Vec<&str> = sources
            .iter()
            .map(|passage| passage.source_id.as_str())
            .collect();
        assert_eq!(source_ids, ["jobs", "brain"]);
        for reply in [
            "Brain service readiness is unknown.",
            "No completed seed was verified.",
            "Gateway is ready. No status owner is configured.",
            "Actor catalog is not ready. No status owner is configured.",
        ] {
            assert!(
                verified_operational_passages(&passages, reply).is_none(),
                "{reply}"
            );
        }
    }

    #[test]
    fn bounds_frames_and_total_evidence_before_use() {
        assert!(qa_frame_len(u32::MAX.to_be_bytes()).is_err());
        assert!(qa_frame_len(0u32.to_be_bytes()).is_err());
        let request = QaWorkerRequest::new(
            "turn-a".into(),
            "snapshot-a".into(),
            "What changed?".into(),
            vec![
                QaPassage::new("check-a".into(), "a".repeat(QA_MAX_EVIDENCE_BYTES)),
                QaPassage::new("check-b".into(), "b".into()),
            ],
        );
        assert!(request.validate().is_err());
    }
}
