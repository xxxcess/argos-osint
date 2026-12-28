//! Watch records are bounded, workstation-local observations. Input commands
//! have no owner, path, provider URL or arbitrary tool arguments.
use serde::Deserialize;
use serde::Serialize;

pub mod check;
pub mod intelligence;
pub mod sources;

pub const WATCH_PATH: &str = "/api/v1/watch";
pub const WATCH_FEATURE: &str = "watch-v1";
/// Owner-scoped lookup by monotonic arrival ID.
pub const WATCH_OBSERVATION_PATH: &str = "/api/v1/watch/observation";
pub const WATCH_OBSERVATION_FEATURE: &str = "watch-observation-v1";

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ObservationQuery {
    pub id: u64,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    #[default]
    Offline,
    Updates,
    Review,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    File,
    Removed,
    Interface,
    Socket,
    Request,
    #[default]
    Gap,
    Lookup,
}

/// Only local read-only actions can be ranked. Network calls require a separate command.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    FileHistory,
    LinkHost,
    Baseline,
    Applications,
    Destination,
    ReviewJob,
    #[default]
    Wait,
}

impl Action {
    /// Stable action and bit order for the policy's eligibility mask.
    pub const INFERENCE_ORDER: [Self; 7] = [
        Self::FileHistory,
        Self::LinkHost,
        Self::Baseline,
        Self::Applications,
        Self::Destination,
        Self::ReviewJob,
        Self::Wait,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            Self::FileHistory => "Compare file history",
            Self::LinkHost => "Link file and request",
            Self::Baseline => "Compare traffic",
            Self::Applications => "Profile applications",
            Self::Destination => "Review destination",
            Self::ReviewJob => "Review request",
            Self::Wait => "Wait for evidence",
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Decision {
    pub ranked: Vec<Action>,
    pub selected: Action,
    pub result: String,
    pub model: String,
    /// Earlier evidence only. The containing observation is the decision cutoff.
    pub related: Vec<u64>,
    /// Absent on records saved before inference receipts were introduced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inference: Option<InferenceReceipt>,
}

/// Why the local selector returned the recorded action.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum InferenceReason {
    ModelSelected,
    ModelWait,
    LowConfidence,
    #[default]
    ModelUnavailable,
    WaitOnlyEligible,
}

/// Model history coverage within the registered workstation's bounded context.
/// Only the most recent 32 arrival slots are checked for gaps and causal age.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct InferenceCoverage {
    pub retained: u8,
    pub dropped_by_history_limit: u16,
    pub dropped_by_bucket_limit: u8,
    pub excluded_by_arrival_cutoff: u8,
    pub excluded_by_time_cutoff: u8,
    pub observed_gaps: u8,
    pub retained_gaps: u8,
}

/// Eligible alternatives before the confidence guard moves Wait to the front.
/// All confidences use the same normalization as the leading action.
/// Use a fixed three-item array in this field to fit the bounded receipt.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(from = "(Action, u32, u32)", into = "(Action, u32, u32)")]
pub struct InferenceCompetition {
    pub runner_up_action: Action,
    pub runner_up_confidence_millionths: u32,
    /// Wait is always eligible and may rank below both leading actions.
    pub wait_confidence_millionths: u32,
}

impl From<(Action, u32, u32)> for InferenceCompetition {
    fn from(
        (runner_up_action, runner_up_confidence_millionths, wait_confidence_millionths): (
            Action,
            u32,
            u32,
        ),
    ) -> Self {
        Self {
            runner_up_action,
            runner_up_confidence_millionths,
            wait_confidence_millionths,
        }
    }
}

impl From<InferenceCompetition> for (Action, u32, u32) {
    fn from(pair: InferenceCompetition) -> Self {
        (
            pair.runner_up_action,
            pair.runner_up_confidence_millionths,
            pair.wait_confidence_millionths,
        )
    }
}

/// The leading eligible output before confidence fallback. Scores are stored
/// in millionths for compact, comparable receipts with finite values.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct InferenceScores {
    pub top_action: Action,
    pub top_logit_millionths: i32,
    pub runner_up_margin_millionths: i32,
    pub confidence_millionths: u32,
    pub threshold_millionths: u32,
    /// Absent on earlier receipts. The final action order may reflect a guard.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub competition: Option<InferenceCompetition>,
}

/// What produced the selected action. A loaded policy does not necessarily act.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionProducer {
    GruV1,
    EligibilityV1,
    ConfidenceGuardV1,
    UnavailableWaitV1,
}

/// Vigil only supports a bundled checkpoint. On success its digest is the
/// receipt's checkpoint_sha256. Rejected bytes never count as a loaded model.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PolicyActivation {
    Bundled,
    RejectedBundle { sha256: String },
}

/// Bounded diagnostics for a single local selection. The parent decision
/// records the model schema, final action and deterministic check result.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct InferenceReceipt {
    /// Bounded admission at selection time. Absent for older records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admission: Option<crate::adaptive::Admission>,
    pub version: u8,
    pub feature_schema: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checkpoint_sha256: Option<String>,
    /// Absent on legacy decisions. Never infer a producer from an installed pack.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub producer: Option<ActionProducer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activation: Option<PolicyActivation>,
    pub cutoff_id: u64,
    /// Size of the original deterministic check window before model truncation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history_rows: Option<u16>,
    pub eligible_mask: u8,
    pub reason: InferenceReason,
    pub coverage: InferenceCoverage,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scores: Option<InferenceScores>,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Observation {
    /// Monotonic arrival order within this workstation, independent of wall-clock jumps.
    pub id: u64,
    pub at_ms: u64,
    pub kind: Kind,
    /// Exact collector that emitted this row. Unrecorded on legacy observations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<sources::SourceKind>,
    pub subject: String,
    pub detail: String,
    pub host: Option<String>,
    pub ip: Option<String>,
    pub sha256: Option<String>,
    pub app: Option<String>,
    /// Job that sent this registered request, when captured by the executor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_id: Option<String>,
    pub sent: u64,
    pub received: u64,
    pub count: u64,
    pub duration_ms: u64,
    pub warning: Option<String>,
    pub reviewed: bool,
    pub decision: Option<Decision>,
    /// Detection and correlation results attached to the batch's last row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intelligence: Option<intelligence::IntelligenceFrame>,
}

impl Observation {
    #[must_use]
    pub fn eligible(&self) -> Vec<Action> {
        let mut actions = Vec::new();
        match self.kind {
            Kind::File | Kind::Request => {
                if self.kind == Kind::File && nonempty(&self.sha256).is_some() {
                    actions.push(Action::FileHistory);
                }
                if self.kind == Kind::Request {
                    actions.push(Action::ReviewJob);
                }
                if nonempty(&self.host).is_some() {
                    actions.extend([Action::LinkHost, Action::Destination]);
                }
            }
            Kind::Interface => actions.extend([Action::Baseline, Action::Applications]),
            Kind::Socket => actions.extend([Action::Applications, Action::Destination]),
            Kind::Removed | Kind::Gap | Kind::Lookup => {}
        }
        actions.push(Action::Wait);
        actions
    }
}

/// Empty optional observation strings represent missing data. Other strings
/// retain their recorded value, including whitespace in a file or app name.
#[must_use]
pub fn nonempty(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|value| !value.is_empty())
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Hour {
    pub start_ms: u64,
    pub subject: String,
    pub sent: u64,
    pub received: u64,
    pub duration_ms: u64,
    pub samples: u64,
}

/// Live policy inventory, independent of decisions retained from older builds.
/// A rejected bundle has no loaded digest. Fallback is a rule, never weights.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PolicyInventory {
    pub bundled_sha256: String,
    pub loaded_sha256: Option<String>,
    pub staging_supported: bool,
    pub unavailable_fallback: ActionProducer,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Snapshot {
    pub hours: Vec<Hour>,
    pub enabled: bool,
    pub access: Access,
    pub observations: Vec<Observation>,
    pub status: String,
    pub feed: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_inventory: Option<PolicyInventory>,
    pub result: Option<String>,
    /// Observations up to this arrival ID predate the active sampler.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_after_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_catalog: Option<sources::SourceCatalog>,
    /// Latest frame of the active source profile. Retained assessments live on rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intelligence: Option<intelligence::IntelligenceFrame>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation_recheck: Option<check::CorrelationRecheck>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    tag = "command",
    content = "arguments",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Command {
    Status,
    Start,
    Stop,
    /// The private broker assigns an ephemeral owner to each native window.
    /// A heartbeat can extend a live sampler, never start one.
    WindowStart {
        lease: u64,
        files: bool,
        network: bool,
    },
    WindowStartSources {
        lease: u64,
        sources: sources::SourceSelection,
    },
    WindowPulse {
        lease: u64,
    },
    WindowStop {
        lease: u64,
    },
    /// One-shot provider actions do not change the legacy session's access.
    WindowRefresh,
    WindowLookup {
        id: u64,
        sha256: String,
    },
    Configure {
        access: Access,
    },
    Refresh,
    Lookup {
        id: u64,
        sha256: String,
    },
    Review {
        id: u64,
        reviewed: bool,
    },
    Run {
        id: u64,
        action: Action,
    },
    RecheckCorrelation {
        id: u64,
    },
}

/// Narrow native IPC. There is no generic command, URL, root path or
/// registration input. The broker obtains all of these from Venture.
#[derive(Deserialize, Serialize)]
#[serde(tag = "vigil_v1", rename_all = "snake_case", deny_unknown_fields)]
pub enum WindowRequest {
    Status,
    ConfirmStart { files: bool, network: bool },
    ConfirmStartSources { sources: sources::SourceSelection },
    Stop,
    Review { id: u64, reviewed: bool },
    Check { id: u64, action: Action },
    RecheckCorrelation { id: u64 },
    ConfirmRefresh,
    ConfirmLookup { id: u64, sha256: String },
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WindowReply {
    pub snapshot: Snapshot,
    pub maintenance: bool,
    pub owned: bool,
    pub exact: Option<Observation>,
}

/// At most one exact retained record per round trip, beyond the rolling view.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WindowFrame {
    pub request: WindowRequest,
    pub selected: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_caller_selected_scope_and_unknown_targets() {
        for json in [
            r#"{"command":"start","path":"/"}"#,
            r#"{"command":"lookup","arguments":{"id":1,"sha256":"abc","url":"any"}}"#,
            r#"{"command":"run","arguments":{"id":1,"action":"fetch"}}"#,
        ] {
            assert!(serde_json::from_str::<Command>(json).is_err());
        }
    }

    #[test]
    fn older_observations_and_snapshots_reopen_without_optional_session_metadata() {
        let snapshot = Snapshot {
            observations: vec![Observation {
                id: 8,
                kind: Kind::Request,
                detail: "HTTP attempt · previous-job · outcome unknown".into(),
                decision: Some(Decision::default()),
                ..Observation::default()
            }],
            ..Snapshot::default()
        };
        let payload = serde_json::to_value(&snapshot).unwrap();
        assert!(payload.get("session_after_id").is_none());
        assert!(payload["observations"][0].get("job_id").is_none());
        assert!(payload["observations"][0]["decision"]
            .get("inference")
            .is_none());
        assert_eq!(
            serde_json::from_value::<Snapshot>(payload).unwrap(),
            snapshot
        );
    }

    #[test]
    fn scores_without_competition_remain_readable() {
        let old = serde_json::json!({
            "top_action": "baseline",
            "top_logit_millionths": 900_000,
            "runner_up_margin_millionths": 20_000,
            "confidence_millionths": 410_000,
            "threshold_millionths": 500_000
        });
        let scores: InferenceScores = serde_json::from_value(old.clone()).unwrap();
        assert!(scores.competition.is_none());
        assert_eq!(serde_json::to_value(scores).unwrap(), old);
    }

    #[test]
    fn empty_optional_strings_cannot_create_eligible_actions() {
        let file = Observation {
            kind: Kind::File,
            host: Some(String::new()),
            sha256: Some(String::new()),
            ..Observation::default()
        };
        assert_eq!(file.eligible(), [Action::Wait]);
        assert_eq!(
            Observation {
                kind: Kind::Request,
                ..file
            }
            .eligible(),
            [Action::ReviewJob, Action::Wait]
        );
    }
}
