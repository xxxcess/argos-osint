//! Registered Inbox QA operations on the selected gateway or local companion.

use std::collections::HashSet;

use super::Client;
use super::ClientError;
use crate::chat::QaCancelRequest;
use crate::chat::QaDeleteThreadRequest;
use crate::chat::QaEventPage;
use crate::chat::QaEventQuery;
use crate::chat::QaOpenThreadRequest;
use crate::chat::QaRelatedActivity;
use crate::chat::QaRelatedActivityRequest;
use crate::chat::QaSettings;
use crate::chat::QaSettingsUpdate;
use crate::chat::QaThread;
use crate::chat::QaThreadScope;
use crate::chat::QaTurn;
use crate::chat::QaTurnRequest;
use crate::chat::QA_CANCEL_PATH;
use crate::chat::QA_EVENTS_PATH;
use crate::chat::QA_HISTORY_PATH;
use crate::chat::QA_LATEST_PATH;
use crate::chat::QA_MAX_RETAINED_TURNS;
use crate::chat::QA_MAX_THREADS;
use crate::chat::QA_RELATED_ACTIVITY_PATH;
use crate::chat::QA_SETTINGS_PATH;
use crate::chat::QA_THREADS_PATH;
use crate::chat::QA_THREAD_DELETE_PATH;
use crate::chat::QA_THREAD_HISTORY_PATH;
use crate::chat::QA_TURNS_PATH;
use crate::chat::QA_VIGIL_LATEST_PATH;
use crate::chat::QA_VIGIL_THREADS_PATH;

pub(super) fn is_qa_route(route: &str) -> bool {
    matches!(
        route,
        QA_SETTINGS_PATH
            | QA_TURNS_PATH
            | QA_LATEST_PATH
            | QA_HISTORY_PATH
            | QA_VIGIL_LATEST_PATH
            | QA_VIGIL_THREADS_PATH
            | QA_THREADS_PATH
            | QA_THREAD_DELETE_PATH
            | QA_THREAD_HISTORY_PATH
            | QA_EVENTS_PATH
            | QA_CANCEL_PATH
            | QA_RELATED_ACTIVITY_PATH
    )
}

impl Client {
    fn require_qa_registration(&self) -> Result<(), ClientError> {
        self.registered_context
            .as_ref()
            .map(|_| ())
            .ok_or(ClientError::InvalidRequest)
    }

    /// Read inference state and the registration's management permission.
    pub async fn qa_settings(&self) -> Result<QaSettings, ClientError> {
        self.require_qa_registration()?;
        self.get(QA_SETTINGS_PATH).await
    }

    /// Change the selected backend's inference state using its current revision.
    pub async fn update_qa_settings(
        &self,
        request: &QaSettingsUpdate,
    ) -> Result<QaSettings, ClientError> {
        self.require_qa_registration()?;
        self.post(QA_SETTINGS_PATH, request).await
    }

    /// Submit a question or replay its original accepted request ID.
    pub async fn submit_qa_turn(&self, request: &QaTurnRequest) -> Result<QaTurn, ClientError> {
        self.require_qa_registration()?;
        request
            .validate()
            .map_err(|_| ClientError::InvalidRequest)?;
        self.post(QA_TURNS_PATH, request).await
    }

    /// Resolve related activity without accepting a turn or reserving a job.
    pub async fn qa_related_activity(
        &self,
        request: &QaRelatedActivityRequest,
    ) -> Result<QaRelatedActivity, ClientError> {
        self.require_qa_registration()?;
        request
            .validate()
            .map_err(|_| ClientError::InvalidRequest)?;
        self.post(QA_RELATED_ACTIVITY_PATH, request).await
    }

    /// Read the latest accepted exchange for this registered workstation.
    pub async fn latest_qa_turn(&self) -> Result<Option<QaTurn>, ClientError> {
        self.require_qa_registration()?;
        self.get(QA_LATEST_PATH).await
    }

    /// Read the latest accepted exchange with Vigil source kinds enabled.
    pub async fn latest_vigil_qa_turn(&self) -> Result<Option<QaTurn>, ClientError> {
        self.require_qa_registration()?;
        self.get(QA_VIGIL_LATEST_PATH).await
    }

    /// Read retained terminal exchanges for this registration, newest first.
    pub async fn qa_history(&self) -> Result<Vec<QaTurn>, ClientError> {
        self.require_qa_registration()?;
        checked_history(self.get(QA_HISTORY_PATH).await?, None)
    }

    /// Read the saved conversations still available to this registration.
    pub async fn qa_threads(&self) -> Result<Vec<QaThread>, ClientError> {
        self.qa_threads_at(QA_THREADS_PATH).await
    }

    /// Read saved conversations including exact Vigil observation anchors.
    pub async fn qa_threads_with_vigil(&self) -> Result<Vec<QaThread>, ClientError> {
        self.qa_threads_at(QA_VIGIL_THREADS_PATH).await
    }

    async fn qa_threads_at(&self, path: &str) -> Result<Vec<QaThread>, ClientError> {
        self.require_qa_registration()?;
        let threads: Vec<QaThread> = self.get(path).await?;
        if threads.len() > QA_MAX_THREADS {
            return Err(ClientError::InvalidResponse);
        }
        let mut scopes = HashSet::with_capacity(threads.len());
        if threads
            .iter()
            .any(|thread| thread.validate().is_err() || !scopes.insert(&thread.scope))
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(threads)
    }

    /// Open or resume a conversation for a source the companion authorizes.
    pub async fn open_qa_thread(
        &self,
        request: &QaOpenThreadRequest,
    ) -> Result<QaThread, ClientError> {
        self.require_qa_registration()?;
        request
            .validate()
            .map_err(|_| ClientError::InvalidRequest)?;
        let thread: QaThread = self.post(QA_THREADS_PATH, request).await?;
        if thread.validate().is_err() || thread.scope != request.scope() {
            return Err(ClientError::InvalidResponse);
        }
        Ok(thread)
    }

    /// Read the selected thread's saved transcript, newest first.
    pub async fn qa_thread_history(
        &self,
        scope: &QaThreadScope,
    ) -> Result<Vec<QaTurn>, ClientError> {
        self.require_qa_registration()?;
        scope.validate().map_err(|_| ClientError::InvalidRequest)?;
        checked_history(self.post(QA_THREAD_HISTORY_PATH, scope).await?, Some(scope))
    }

    /// Delete a saved source conversation using the observed list entry.
    pub async fn delete_qa_thread(
        &self,
        request: &QaDeleteThreadRequest,
    ) -> Result<(), ClientError> {
        self.require_qa_registration()?;
        request
            .validate()
            .map_err(|_| ClientError::InvalidRequest)?;
        self.post(QA_THREAD_DELETE_PATH, request).await
    }

    /// Resume the selected turn from a cursor, waiting briefly for new events when requested.
    pub async fn qa_events(&self, query: &QaEventQuery) -> Result<QaEventPage, ClientError> {
        self.require_qa_registration()?;
        query.validate().map_err(|_| ClientError::InvalidRequest)?;
        self.get_with_query(QA_EVENTS_PATH, query).await
    }

    /// Stop an accepted turn and return the exchange with any committed findings.
    pub async fn cancel_qa_turn(&self, request: &QaCancelRequest) -> Result<QaTurn, ClientError> {
        self.require_qa_registration()?;
        request
            .validate()
            .map_err(|_| ClientError::InvalidRequest)?;
        self.post(QA_CANCEL_PATH, request).await
    }
}

fn checked_history(
    turns: Vec<QaTurn>,
    scope: Option<&QaThreadScope>,
) -> Result<Vec<QaTurn>, ClientError> {
    if turns.len() > QA_MAX_RETAINED_TURNS
        || turns.iter().any(|turn| {
            !turn.state.is_terminal()
                || turn.provisional_reply.is_some()
                || scope.is_some_and(|scope| turn.thread.as_ref() != Some(scope))
        })
    {
        return Err(ClientError::InvalidResponse);
    }
    Ok(turns)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::MAX_EVENT_WAIT_SECS;
    use crate::connect::RegistrationReceipt;
    use crate::context::MutationContext;
    use crate::context::RegisteredContext;

    fn registered_client() -> (Client, MutationContext) {
        let receipt = RegistrationReceipt::new(
            "deployment".into(),
            "node".into(),
            "qa-registration".into(),
            None,
            1,
        );
        let context = RegisteredContext::new(
            receipt,
            1,
            1,
            "current-configuration".into(),
            "current-access".into(),
        )
        .expect("registered context");
        let client = Client::new("http://127.0.0.1:1", None)
            .expect("client")
            .with_registered_context(&context)
            .expect("attach context");
        let mutation = MutationContext::new(&context);
        (client, mutation)
    }

    #[tokio::test]
    async fn qa_submit_events_and_cancel_validate_before_connecting() {
        let (client, mutation) = registered_client();

        let mut invalid_turn = QaTurnRequest::new(
            "qa-req-1".into(),
            mutation.clone(),
            "Is actor search ready?".into(),
            None,
        )
        .expect("valid request");
        invalid_turn.question = "   ".into();
        assert_eq!(
            client.submit_qa_turn(&invalid_turn).await,
            Err(ClientError::InvalidRequest)
        );

        assert_eq!(
            client
                .qa_events(&QaEventQuery::new("../bad".into(), 0, 0))
                .await,
            Err(ClientError::InvalidRequest)
        );
        assert_eq!(
            client
                .qa_events(&QaEventQuery::new(
                    "turn-1".into(),
                    0,
                    MAX_EVENT_WAIT_SECS + 1
                ))
                .await,
            Err(ClientError::InvalidRequest)
        );

        assert_eq!(
            client
                .cancel_qa_turn(&QaCancelRequest::new(mutation, "../bad".into()))
                .await,
            Err(ClientError::InvalidRequest)
        );
    }
}
