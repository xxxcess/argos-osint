//! Registered local-only resource admission calls.

use super::Client;
use super::ClientError;
use super::ClientTransport;
use crate::ipc::IpcOperation;
use crate::resource_admission::JobResources;
use crate::resource_admission::ResourceAdmissionRequest;
use crate::resource_admission::ResourceSettingsStatus;
use crate::resource_admission::RESOURCE_ADMISSION_FEATURE;

impl Client {
    /// Check the companion's advertised contract without selecting an HTTP fallback.
    #[must_use]
    pub fn supports_resource_admission(&self) -> bool {
        self.capabilities().is_some_and(|capabilities| {
            capabilities
                .features
                .iter()
                .any(|feature| feature == RESOURCE_ADMISSION_FEATURE)
        })
    }

    /// Read the current desired/effective settings from the companion.
    pub async fn resource_settings_status(&self) -> Result<ResourceSettingsStatus, ClientError> {
        self.resource_admission(ResourceAdmissionRequest::SettingsStatus)
            .await
    }

    /// Notify the companion after atomically saving its private settings file.
    pub async fn refresh_resource_settings(&self) -> Result<ResourceSettingsStatus, ClientError> {
        self.resource_admission(ResourceAdmissionRequest::RefreshSettings)
            .await
    }

    /// Read current grants and waits for one authorized, exact job.
    pub async fn job_resources(&self, job_id: &str) -> Result<Option<JobResources>, ClientError> {
        if job_id.is_empty() || job_id.len() > 512 || job_id.chars().any(char::is_control) {
            return Err(ClientError::InvalidRequest);
        }
        self.resource_admission(ResourceAdmissionRequest::JobStatus {
            job_id: job_id.to_owned(),
        })
        .await
    }

    async fn resource_admission<T: serde::de::DeserializeOwned>(
        &self,
        request: ResourceAdmissionRequest,
    ) -> Result<T, ClientError> {
        let ClientTransport::LocalIpc(ipc) = &self.transport else {
            return Err(ClientError::InvalidRoute);
        };
        if !self.supports_resource_admission() || self.registered_context.is_none() {
            return Err(ClientError::InvalidRequest);
        }
        ipc.request_json(
            self.registered_context.clone(),
            IpcOperation::ResourceAdmission(request),
        )
        .await
    }
}
