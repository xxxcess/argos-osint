//! Durable Inbox conversation identities and list entries.

use std::fmt;

use serde::Deserialize;
use serde::Serialize;

use crate::context::MutationContext;

use super::label;
use super::ChatInputError;
use super::ChatSourceKind;
use super::ChatSourceReference;
use super::MAX_LABEL_BYTES;

/// List saved threads or explicitly open a source thread over private Embedded IPC.
pub const QA_THREADS_PATH: &str = "/api/v2/workstation/chat/threads";
/// Read the bounded transcript of a selected thread over private Embedded IPC.
pub const QA_THREAD_HISTORY_PATH: &str = "/api/v2/workstation/chat/thread-history";
/// Delete the selected source conversation over private Embedded IPC.
pub const QA_THREAD_DELETE_PATH: &str = "/api/v2/workstation/chat/thread-delete";
/// Maximum saved threads per workstation registration, including General.
pub const QA_MAX_THREADS: usize = 16;
/// Private Embedded Assistant can resolve the exact finding in a published analysis job.
pub const QA_ANALYSIS_FINDINGS_FEATURE: &str = "inbox-qa-analysis-findings-v1";

/// Private Embedded Assistant can resolve an exact retained Vigil observation.
pub const QA_VIGIL_OBSERVATIONS_FEATURE: &str = "inbox-qa-vigil-observations-v1";
/// Opt in to thread entries using source kinds introduced by the Vigil capability.
pub const QA_VIGIL_THREADS_PATH: &str = "/api/v2/workstation/chat/threads/vigil-v1";
/// Resume a current turn that may be anchored to an exact Vigil observation.
pub const QA_VIGIL_LATEST_PATH: &str = "/api/v2/workstation/chat/latest/vigil-v1";

// This identity is outside the original launch-ID length and cannot alias an
// existing job thread. The backend still verifies the identified finding.
const ANALYSIS_FINDING_PREFIX: &str = "finding-";

fn valid_analysis_finding(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// A registration's general conversation or the conversation for one named source.
#[derive(Clone, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum QaThreadScope {
    General,
    Source {
        source: ChatSourceReference,
    },
    /// A source opened explicitly with a distinct launch identity.
    SourceInstance {
        source: ChatSourceReference,
        instance_id: String,
    },
}

impl fmt::Debug for QaThreadScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::General => f.write_str("General"),
            Self::Source { .. } | Self::SourceInstance { .. } => f.write_str("Source(..)"),
        }
    }
}

impl QaThreadScope {
    /// Return the typed anchor of a source thread.
    #[must_use]
    pub fn source(&self) -> Option<&ChatSourceReference> {
        match self {
            Self::General => None,
            Self::Source { source } | Self::SourceInstance { source, .. } => Some(source),
        }
    }

    /// Check the scope shape before the backend independently resolves its source.
    pub fn validate(&self) -> Result<(), ChatInputError> {
        if let Self::SourceInstance {
            source,
            instance_id,
        } = self
        {
            if source.kind == ChatSourceKind::VigilObservation {
                return Err(ChatInputError::InvalidThreadScope);
            }
            if self.analysis_finding_id().is_none() && !super::request_id(instance_id) {
                return Err(ChatInputError::InvalidRequestId);
            }
        }
        self.source().map_or(Ok(()), validate_source)
    }

    /// Resolve a canonical, positive arrival ID. The registration supplies the owner.
    #[must_use]
    pub fn vigil_observation_id(&self) -> Option<u64> {
        match self {
            Self::Source { source } => vigil_observation_id(source),
            _ => None,
        }
    }

    /// Resolve the selected finding within this instance's authorized publication job.
    #[must_use]
    pub fn analysis_finding_id(&self) -> Option<&str> {
        let Self::SourceInstance {
            source,
            instance_id,
        } = self
        else {
            return None;
        };
        if source.kind != ChatSourceKind::Job {
            return None;
        }
        instance_id
            .strip_prefix(ANALYSIS_FINDING_PREFIX)
            .filter(|id| valid_analysis_finding(id))
    }
}

fn vigil_observation_id(source: &ChatSourceReference) -> Option<u64> {
    if source.kind != ChatSourceKind::VigilObservation {
        return None;
    }
    let id = source.id.parse::<i64>().ok()?;
    (id > 0 && source.id == id.to_string()).then_some(id as u64)
}

fn validate_source(source: &ChatSourceReference) -> Result<(), ChatInputError> {
    if !matches!(source.kind, ChatSourceKind::Job | ChatSourceKind::Readiness)
        && vigil_observation_id(source).is_none()
    {
        return Err(ChatInputError::InvalidThreadScope);
    }
    source.validate()
}

/// Open an authorized source thread. A launch ID requests a new conversation.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct QaOpenThreadRequest {
    pub source: ChatSourceReference,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_id: Option<String>,
}

impl fmt::Debug for QaOpenThreadRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("QaOpenThreadRequest(..)")
    }
}

impl QaOpenThreadRequest {
    /// Construct a request for one supported source.
    pub fn new(source: ChatSourceReference) -> Result<Self, ChatInputError> {
        let request = Self {
            source,
            launch_id: None,
        };
        request.validate()?;
        Ok(request)
    }

    /// Bind the open request to one deliberate source activation and its retries.
    pub fn with_launch_id(mut self, launch_id: String) -> Result<Self, ChatInputError> {
        self.launch_id = Some(launch_id);
        self.validate()?;
        Ok(self)
    }

    /// Bind a conversation to one published finding identity using its existing
    /// source-instance slot. Reopening the same finding reuses that conversation.
    pub fn with_analysis_finding(self, finding_id: &str) -> Result<Self, ChatInputError> {
        if self.source.kind != ChatSourceKind::Job || !valid_analysis_finding(finding_id) {
            return Err(ChatInputError::InvalidThreadScope);
        }
        self.with_launch_id(format!("{ANALYSIS_FINDING_PREFIX}{finding_id}"))
    }

    /// Return the same identity on each retry of this launch.
    #[must_use]
    pub fn scope(&self) -> QaThreadScope {
        match &self.launch_id {
            Some(instance_id) => QaThreadScope::SourceInstance {
                source: self.source.clone(),
                instance_id: instance_id.clone(),
            },
            None => QaThreadScope::Source {
                source: self.source.clone(),
            },
        }
    }

    /// Validate the typed source and launch identity before dispatch.
    pub fn validate(&self) -> Result<(), ChatInputError> {
        self.scope().validate()
    }
}

#[cfg(test)]
mod finding_scope_tests {
    use super::*;

    #[test]
    fn vigil_scope_is_canonical_and_deterministic() {
        let request = |id: &str| {
            QaOpenThreadRequest::new(
                ChatSourceReference::new(ChatSourceKind::VigilObservation, id.into()).unwrap(),
            )
        };
        let first = request("64").unwrap();
        let scoped = first.scope();
        let decoded: QaThreadScope =
            serde_json::from_str(&serde_json::to_string(&scoped).unwrap()).unwrap();
        assert_eq!(scoped, decoded);
        assert_eq!(decoded.vigil_observation_id(), Some(64));
        assert_eq!(request("64").unwrap().scope(), scoped);
        assert_ne!(request("65").unwrap().scope(), scoped);
        assert!(first.with_launch_id("fixture-launch-123".into()).is_err());
        assert!(request("064").is_err());
        assert!(request("0").is_err());
        assert!(request("9223372036854775808").is_err());
    }

    #[test]
    fn finding_instances_keep_the_exact_job_and_selection() {
        let job = ChatSourceReference::new(ChatSourceKind::Job, "publication-1".into()).unwrap();
        let first = "a".repeat(64);
        let second = "b".repeat(64);
        let other_job =
            ChatSourceReference::new(ChatSourceKind::Job, "publication-2".into()).unwrap();
        let open = QaOpenThreadRequest::new(job.clone()).unwrap();
        let scoped = open.clone().with_analysis_finding(&first).unwrap().scope();
        let encoded = serde_json::to_string(&scoped).unwrap();
        let restored: QaThreadScope = serde_json::from_str(&encoded).unwrap();
        assert_eq!(restored, scoped);
        assert_eq!(restored.source(), Some(&job));
        assert_eq!(restored.analysis_finding_id(), Some(first.as_str()));
        assert!(restored.validate().is_ok());
        assert_ne!(scoped, open.scope());
        assert_ne!(
            scoped,
            open.clone().with_analysis_finding(&second).unwrap().scope()
        );
        assert_ne!(
            scoped,
            QaOpenThreadRequest::new(other_job)
                .unwrap()
                .with_analysis_finding(&first)
                .unwrap()
                .scope()
        );
        assert!(open.with_analysis_finding("not-a-finding").is_err());
        let readiness =
            ChatSourceReference::new(ChatSourceKind::Readiness, "gateway".into()).unwrap();
        let invalid = QaOpenThreadRequest::new(readiness).unwrap();
        assert!(invalid.with_analysis_finding(&first).is_err());
    }
}

/// Delete the observed revision of a saved source conversation.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct QaDeleteThreadRequest {
    pub context: MutationContext,
    pub scope: QaThreadScope,
    pub expected_updated_at: i64,
}

impl fmt::Debug for QaDeleteThreadRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("QaDeleteThreadRequest(..)")
    }
}

impl QaDeleteThreadRequest {
    /// Pin deletion to the registration and observed source thread.
    pub fn new(
        context: MutationContext,
        scope: QaThreadScope,
        expected_updated_at: i64,
    ) -> Result<Self, ChatInputError> {
        let request = Self {
            context,
            scope,
            expected_updated_at,
        };
        request.validate()?;
        Ok(request)
    }

    /// Require a source scope and the UTC activity time returned by the companion.
    pub fn validate(&self) -> Result<(), ChatInputError> {
        if self.expected_updated_at <= 0 || self.scope.source().is_none() {
            return Err(ChatInputError::InvalidThreadScope);
        }
        self.scope.validate()
    }
}

/// A saved conversation entry. The title comes from the backend's authorized source.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[non_exhaustive]
pub struct QaThread {
    pub scope: QaThreadScope,
    pub title: String,
    /// Last activity in UTC Unix milliseconds.
    pub updated_at: i64,
}

impl fmt::Debug for QaThread {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("QaThread")
            .field("scope", &self.scope)
            .finish_non_exhaustive()
    }
}

impl QaThread {
    /// Build the list entry for an authorized saved thread.
    #[must_use]
    pub fn new(scope: QaThreadScope, title: String, updated_at: i64) -> Self {
        Self {
            scope,
            title,
            updated_at,
        }
    }

    pub(crate) fn validate(&self) -> Result<(), ChatInputError> {
        self.scope.validate()?;
        if !label(&self.title, MAX_LABEL_BYTES) {
            return Err(ChatInputError::InvalidLabel);
        }
        Ok(())
    }
}
