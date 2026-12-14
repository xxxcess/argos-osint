//! Studio uses the client's existing registered request context.

use super::Client;
use super::ClientError;
use crate::studio::StudioRequest;
use crate::studio::StudioResponse;
use crate::studio::STUDIO_PATH;

impl Client {
    /// Read or mutate an investigation or exact finding review.
    pub async fn studio(&self, request: StudioRequest) -> Result<StudioResponse, ClientError> {
        if self.registered_context.is_none() || !request.is_valid() {
            return Err(ClientError::InvalidRequest);
        }
        self.post(STUDIO_PATH, &request).await
    }
}
