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

/// A registration's general conversation or the conversation for one named source.
#[derive(Clone, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum QaThreadScope {
    General,
    Source { source: ChatSourceReference },
}

impl fmt::Debug for QaThreadScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::General => f.write_str("General"),
            Self::Source { .. } => f.write_str("Source(..)"),
        }
    }
}

impl QaThreadScope {
    /// Return the typed anchor of a source thread.
    #[must_use]
    pub fn source(&self) -> Option<&ChatSourceReference> {
        match self {
            Self::General => None,
            Self::Source { source } => Some(source),
        }
    }

    /// Check the scope shape before the backend independently resolves its source.
    pub fn validate(&self) -> Result<(), ChatInputError> {
        self.source().map_or(Ok(()), validate_source)
    }
}

fn validate_source(source: &ChatSourceReference) -> Result<(), ChatInputError> {
    if !matches!(source.kind, ChatSourceKind::Job | ChatSourceKind::Readiness) {
        return Err(ChatInputError::InvalidThreadScope);
    }
    source.validate()
}

/// Open or resume the conversation for one authorized source.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct QaOpenThreadRequest {
    pub source: ChatSourceReference,
}

impl fmt::Debug for QaOpenThreadRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("QaOpenThreadRequest(..)")
    }
}

impl QaOpenThreadRequest {
    /// Construct a request for one job or readiness check.
    pub fn new(source: ChatSourceReference) -> Result<Self, ChatInputError> {
        let request = Self { source };
        request.validate()?;
        Ok(request)
    }

    /// Validate the typed source before dispatch.
    pub fn validate(&self) -> Result<(), ChatInputError> {
        validate_source(&self.source)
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
