//! BBK operations on the Embedded companion.

use super::Client;
use super::ClientError;
use crate::bbk::AutopilotProgress;
use crate::bbk::AutopilotProgressQuery;
use crate::bbk::AutopilotRequest;
use crate::bbk::Candidates;
use crate::bbk::CandidatesQuery;
use crate::bbk::CommandReceipt;
use crate::bbk::CommandRequest;
use crate::bbk::ControlRequest;
use crate::bbk::HistoryPage;
use crate::bbk::HistoryQuery;
use crate::bbk::SessionCreateRequest;
use crate::bbk::SessionQuery;
use crate::bbk::SessionView;
use crate::bbk::SessionsPage;
use crate::bbk::SessionsQuery;
use crate::bbk::BBK_AUTOPILOT_PATH;
use crate::bbk::BBK_AUTOPILOT_PROGRESS_PATH;
use crate::bbk::BBK_CANDIDATES_PATH;
use crate::bbk::BBK_COMMANDS_PATH;
use crate::bbk::BBK_HISTORY_PATH;
use crate::bbk::BBK_PAUSE_PATH;
use crate::bbk::BBK_RESUME_PATH;
use crate::bbk::BBK_SESSIONS_PATH;
use crate::bbk::BBK_SESSION_CREATE_PATH;
use crate::bbk::BBK_SESSION_PATH;
use crate::bbk::RULESET_V1;

impl Client {
    fn require_bbk_registration(&self) -> Result<(), ClientError> {
        self.registered_context
            .as_ref()
            .map(|_| ())
            .ok_or(ClientError::InvalidRequest)
    }

    /// Start a BBK game from two locked rosters.
    pub async fn bbk_create_session(
        &self,
        request: &SessionCreateRequest,
    ) -> Result<SessionView, ClientError> {
        self.require_bbk_registration()?;
        request
            .validate(&RULESET_V1)
            .map_err(|_| ClientError::InvalidRequest)?;
        self.post(BBK_SESSION_CREATE_PATH, request).await
    }

    /// Page this workstation's BBK sessions, newest first.
    pub async fn bbk_sessions(&self, query: &SessionsQuery) -> Result<SessionsPage, ClientError> {
        self.require_bbk_registration()?;
        query.validate().map_err(|_| ClientError::InvalidRequest)?;
        self.post(BBK_SESSIONS_PATH, query).await
    }

    /// Read a session's live head from one player's perspective.
    pub async fn bbk_session(&self, query: &SessionQuery) -> Result<SessionView, ClientError> {
        self.require_bbk_registration()?;
        self.post(BBK_SESSION_PATH, query).await
    }

    /// Page a session's recorded turns.
    pub async fn bbk_history(&self, query: &HistoryQuery) -> Result<HistoryPage, ClientError> {
        self.require_bbk_registration()?;
        query.validate().map_err(|_| ClientError::InvalidRequest)?;
        self.post(BBK_HISTORY_PATH, query).await
    }

    /// The active unit's deterministic plan shortlist.
    pub async fn bbk_candidates(&self, query: &CandidatesQuery) -> Result<Candidates, ClientError> {
        self.require_bbk_registration()?;
        self.post(BBK_CANDIDATES_PATH, query).await
    }

    /// Send a confirmed manual command batch.
    pub async fn bbk_command(
        &self,
        request: &CommandRequest,
    ) -> Result<CommandReceipt, ClientError> {
        self.require_bbk_registration()?;
        request
            .validate()
            .map_err(|_| ClientError::InvalidRequest)?;
        self.post(BBK_COMMANDS_PATH, request).await
    }

    /// Run the active Auto pilot unit's turn.
    pub async fn bbk_autopilot(
        &self,
        request: &AutopilotRequest,
    ) -> Result<CommandReceipt, ClientError> {
        self.require_bbk_registration()?;
        self.post(BBK_AUTOPILOT_PATH, request).await
    }

    /// Read revision-scoped Auto pilot progress for the registered workstation.
    pub async fn bbk_autopilot_progress(
        &self,
        query: &AutopilotProgressQuery,
    ) -> Result<Option<AutopilotProgress>, ClientError> {
        self.require_bbk_registration()?;
        self.post(BBK_AUTOPILOT_PROGRESS_PATH, query).await
    }

    /// Ask Embedded to switch the registered workspace, returning only the match count.
    pub async fn bbk_migration(
        &self,
        operation: crate::ipc::BbkMigration,
    ) -> Result<usize, ClientError> {
        self.require_bbk_registration()?;
        self.post(crate::ipc::BBK_MIGRATION_PATH, &operation).await
    }

    /// Pause a session.
    pub async fn bbk_pause(&self, request: &ControlRequest) -> Result<SessionView, ClientError> {
        self.require_bbk_registration()?;
        self.post(BBK_PAUSE_PATH, request).await
    }

    /// Resume a session, optionally changing unit controllers.
    pub async fn bbk_resume(&self, request: &ControlRequest) -> Result<SessionView, ClientError> {
        self.require_bbk_registration()?;
        self.post(BBK_RESUME_PATH, request).await
    }
}
