//! Local dataset analysis and bounded generic CSV upload.

use std::sync::Arc;
use std::time::Duration;

use sha2::Digest;
use sha2::Sha256;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncSeekExt;

use super::Client;
use super::ClientError;
use super::ClientTransport;
use super::PendingLocalUpload;
use crate::analysis::AnalysisRequest;
use crate::analysis::AnalysisResponse;
use crate::analysis::CsvDelimiter;
use crate::analysis::CsvUploadRequest;
use crate::analysis::DatasetKey;
use crate::analysis::DatasetRef;
use crate::analysis::MAX_ANALYSIS_CSV_BYTES;
use crate::ipc::IpcOperation;
use crate::ipc::IpcPayload;
use crate::ipc::LocalIpcClient;
use crate::ipc::MAX_IPC_CHUNK_BYTES;

const ANALYSIS_IMPORT_TIMEOUT: Duration = Duration::from_secs(30 * 60);

impl Client {
    fn analysis_ipc(&self) -> Result<&Arc<LocalIpcClient>, ClientError> {
        if self.registered_context.is_none() {
            return Err(ClientError::InvalidRequest);
        }
        match &self.transport {
            ClientTransport::LocalIpc(ipc) => Ok(ipc),
            ClientTransport::Http(_) => Err(ClientError::InvalidRoute),
        }
    }

    /// Send an analysis request over registered Embedded IPC.
    pub async fn analysis(
        &self,
        request: AnalysisRequest,
    ) -> Result<AnalysisResponse, ClientError> {
        let ipc = self.analysis_ipc()?;
        request
            .validate()
            .map_err(|_| ClientError::InvalidRequest)?;
        match ipc
            .request_payload(
                self.registered_context.clone(),
                IpcOperation::Analysis(request),
            )
            .await?
        {
            IpcPayload::Analysis(response) => Ok(response),
            _ => Err(ClientError::InvalidResponse),
        }
    }

    /// Import an already-open, user-selected UTF-8 CSV over registered Embedded
    /// IPC. Hash and transfer passes both use bounded buffers.
    pub async fn upload_analysis_csv(
        &self,
        mut file: tokio::fs::File,
        title: String,
        delimiter: CsvDelimiter,
    ) -> Result<DatasetRef, ClientError> {
        let ipc = self.analysis_ipc()?;
        let metadata = file
            .metadata()
            .await
            .map_err(|_| ClientError::InvalidRequest)?;
        if !metadata.is_file() || metadata.len() == 0 {
            return Err(ClientError::InvalidRequest);
        }
        let size = metadata.len();
        if size > MAX_ANALYSIS_CSV_BYTES {
            return Err(ClientError::RequestTooLarge);
        }
        let sha256 = hash_file(&mut file, size).await?;
        let request = CsvUploadRequest::new(title, sha256, size, delimiter)
            .map_err(|_| ClientError::InvalidRequest)?;
        let AnalysisResponse::UploadTicket { upload_id } =
            self.analysis(AnalysisRequest::UploadStart(request)).await?
        else {
            return Err(ClientError::InvalidResponse);
        };
        if !(1..=64).contains(&upload_id.len())
            || !upload_id.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
            })
        {
            return Err(ClientError::InvalidResponse);
        }
        let mut pending = PendingLocalUpload {
            ipc: Arc::clone(ipc),
            registration: self.registered_context.clone(),
            upload_id: Some(upload_id.clone()),
        };
        self.upload_file_chunks(ipc, &upload_id, &mut file, size)
            .await?;
        let finish = ipc
            .as_ref()
            .clone()
            .with_request_timeout(ANALYSIS_IMPORT_TIMEOUT);
        let IpcPayload::Analysis(AnalysisResponse::Dataset(dataset)) = finish
            .request_payload(
                self.registered_context.clone(),
                IpcOperation::DatasetUploadFinish { upload_id },
            )
            .await?
        else {
            return Err(ClientError::InvalidResponse);
        };
        dataset
            .validate()
            .map_err(|_| ClientError::InvalidResponse)?;
        if !matches!(dataset.key, DatasetKey::Csv { .. }) {
            return Err(ClientError::InvalidResponse);
        }
        pending.upload_id = None;
        Ok(dataset)
    }
}

async fn hash_file(file: &mut tokio::fs::File, size: u64) -> Result<String, ClientError> {
    file.rewind()
        .await
        .map_err(|_| ClientError::InvalidRequest)?;
    let mut digest = Sha256::new();
    let mut buffer = vec![0; MAX_IPC_CHUNK_BYTES];
    let mut remaining = size;
    loop {
        let count = file
            .read(&mut buffer)
            .await
            .map_err(|_| ClientError::Transport)?;
        if count == 0 {
            break;
        }
        remaining = remaining
            .checked_sub(count as u64)
            .ok_or(ClientError::InvalidRequest)?;
        digest.update(&buffer[..count]);
    }
    if remaining != 0 {
        return Err(ClientError::InvalidRequest);
    }
    file.rewind()
        .await
        .map_err(|_| ClientError::InvalidRequest)?;
    Ok(format!("{:x}", digest.finalize()))
}
