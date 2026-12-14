//! Bounded CSV validation, owner-scoped row staging and atomic visibility.

use std::collections::BTreeSet;
use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use anyhow::Result;
use fleetworks_contracts::analysis::{
    CsvUploadRequest, DatasetRef, MAX_ANALYSIS_FIELDS, MAX_ANALYSIS_FIELD_BYTES,
    MAX_ANALYSIS_VALUE_BYTES,
};
use fleetworks_contracts::context::RegisteredContext;
use sha2::{Digest, Sha256};
use surrealdb::types::{RecordId, SurrealValue};
use tokio::sync::mpsc;

use super::super::connect_registry::{self, RegistryAuthority};
use super::super::job_resources::{CpuSlice, Grant};
use super::super::jobs::{rid, run, take};
use super::super::repo::Repository;
use super::super::tx::{run_tx, RetryPolicy, Tx, TxError};
use super::{csv_dataset_in, csv_row_key, hash, MAX_CSV_DATASETS};

const MAX_RAW_RECORD_BYTES: usize = MAX_ANALYSIS_FIELDS * (2 * MAX_ANALYSIS_VALUE_BYTES + 4);
const MAX_ROWS: u64 = 5_000_000;
const MAX_BATCH_ROWS: usize = 128;
const MAX_BATCH_BYTES: usize = 512 * 1024;
const CAPACITY: &str = "analysis_dataset_capacity";
const CANCELLED: &str = "analysis_csv_cancelled";
const UNAUTHORIZED: &str = "analysis_csv_authority_changed";

/// Client-safe import diagnostics. No source bytes, column values, titles or paths.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CsvImportError {
    AccessChanged,
    AmbiguousDelimiter,
    Cancelled,
    Capacity,
    Header,
    Integrity,
    Malformed { line: Option<u64> },
    RowLimit,
    ValueLimit { line: u64 },
}

impl fmt::Display for CsvImportError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AccessChanged => formatter.write_str("Dataset access changed. Reconnect and retry."),
            Self::AmbiguousDelimiter => {
                formatter.write_str("Choose comma, tab, or semicolon for this file.")
            }
            Self::Cancelled => formatter.write_str("CSV ingestion cancelled."),
            Self::Capacity => formatter.write_str("The workstation reached its CSV ingestion capacity."),
            Self::Header => formatter.write_str(
                "Use a UTF-8 header with 1 to 64 distinct, nonempty column names (up to 128 bytes each).",
            ),
            Self::Integrity => formatter.write_str("The staged file changed. Select the file again."),
            Self::Malformed { line: Some(line) } => {
                write!(formatter, "Invalid UTF-8 or malformed CSV near line {line}.")
            }
            Self::Malformed { line: None } => {
                formatter.write_str("CSV has invalid quoting or a record exceeds the byte limit.")
            }
            Self::RowLimit => formatter.write_str("Split CSV files with more than 5 million records."),
            Self::ValueLimit { line } => {
                write!(formatter, "A cell near line {line} exceeds 4096 bytes.")
            }
        }
    }
}

impl std::error::Error for CsvImportError {}

type Auth<'a> = Option<(&'a RegistryAuthority, &'a RegisteredContext)>;

async fn authorize(tx: &Tx, owner: &str, auth: Auth<'_>) -> Result<(), TxError> {
    if let Some((authority, expected)) = auth {
        let current = connect_registry::validate_registration_in(
            tx,
            authority,
            &expected.registration_id,
            expected.registration_revision,
        )
        .await
        .map_err(|error| match error {
            TxError::Abort(_) => TxError::Abort(UNAUTHORIZED.into()),
            error => error,
        })?;
        if current.workstation_id != owner
            || current.context_revision != expected.context_revision
            || current.scope_revision != expected.scope_revision
            || current.configuration_epoch != expected.configuration_epoch
        {
            return Err(TxError::Abort(UNAUTHORIZED.into()));
        }
    }
    Ok(())
}

fn import_error(error: TxError) -> anyhow::Error {
    match &error {
        TxError::Abort(reason) if reason == CAPACITY => CsvImportError::Capacity.into(),
        TxError::Abort(reason) if reason == CANCELLED => CsvImportError::Cancelled.into(),
        TxError::Abort(reason) if reason == UNAUTHORIZED => CsvImportError::AccessChanged.into(),
        _ => error.into(),
    }
}

#[derive(Clone, Copy)]
enum Quotes {
    Start,
    Unquoted,
    Quoted,
    Closed,
}

// csv::Reader is permissive about quotes and may stretch its buffers to fit a
// very long record. This guard checks strict quote boundaries and caps raw
// logical-record bytes before csv::Reader can allocate for them.
struct Input<'a, R> {
    reader: R,
    cancel: &'a AtomicBool,
    delimiter: u8,
    byte_limit: u64,
    bytes: u64,
    record_bytes: usize,
    previous_bytes: usize,
    after_cr: bool,
    bom_prefix: bool,
    quotes: Quotes,
    digest: Sha256,
}

impl<'a, R: Read> Input<'a, R> {
    fn new(reader: R, cancel: &'a AtomicBool, delimiter: u8, byte_limit: u64) -> Self {
        Self {
            reader,
            cancel,
            delimiter,
            byte_limit,
            bytes: 0,
            record_bytes: 0,
            previous_bytes: 0,
            after_cr: false,
            bom_prefix: true,
            quotes: Quotes::Start,
            digest: Sha256::new(),
        }
    }

    fn observe(&mut self, byte: u8) -> io::Result<()> {
        self.bytes += 1;
        self.record_bytes += 1;
        if self.bytes > self.byte_limit {
            return Err(io::Error::other(CsvImportError::Integrity));
        }
        if self.record_bytes > MAX_RAW_RECORD_BYTES {
            return Err(malformed_io());
        }
        if self.bom_prefix && self.bytes <= 3 {
            self.bom_prefix = byte == [0xef, 0xbb, 0xbf][self.bytes as usize - 1];
            if self.bom_prefix {
                return Ok(());
            }
        }
        if self.after_cr {
            self.after_cr = false;
            if byte == b'\n' {
                if self.previous_bytes == MAX_RAW_RECORD_BYTES {
                    return Err(malformed_io());
                }
                self.record_bytes = 0;
                return Ok(());
            }
        }
        match (self.quotes, byte) {
            (Quotes::Quoted, b'"') => self.quotes = Quotes::Closed,
            (Quotes::Quoted, _) => {}
            (Quotes::Start | Quotes::Closed, b'"') => self.quotes = Quotes::Quoted,
            (Quotes::Unquoted, b'"') => return Err(malformed_io()),
            (_, byte) if byte == self.delimiter => self.quotes = Quotes::Start,
            (_, b'\r' | b'\n') => {
                self.previous_bytes = self.record_bytes;
                self.record_bytes = 0;
                self.after_cr = byte == b'\r';
                self.quotes = Quotes::Start;
            }
            (Quotes::Closed, _) => return Err(malformed_io()),
            (_, _) => self.quotes = Quotes::Unquoted,
        }
        Ok(())
    }
}

fn malformed_io() -> io::Error {
    io::Error::other(CsvImportError::Malformed { line: None })
}

impl<R: Read> Read for Input<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.cancel.load(Ordering::Acquire) {
            return Err(io::Error::other(CsvImportError::Cancelled));
        }
        let count = self.reader.read(buffer)?;
        for byte in &buffer[..count] {
            self.observe(*byte)?;
        }
        if count == 0 && matches!(self.quotes, Quotes::Quoted) {
            return Err(malformed_io());
        }
        self.digest.update(&buffer[..count]);
        Ok(count)
    }
}

fn csv_error(error: &::csv::Error) -> CsvImportError {
    if let ::csv::ErrorKind::Io(error) = error.kind() {
        if let Some(diagnostic) = error
            .get_ref()
            .and_then(|reason| reason.downcast_ref::<CsvImportError>())
        {
            return *diagnostic;
        }
    }
    CsvImportError::Malformed {
        line: error.position().map(::csv::Position::line),
    }
}

fn valid_header(header: &::csv::StringRecord) -> bool {
    let mut names = BTreeSet::new();
    !header.is_empty()
        && header.len() <= MAX_ANALYSIS_FIELDS
        && header.iter().all(|name| {
            !name.trim().is_empty()
                && name.len() <= MAX_ANALYSIS_FIELD_BYTES
                && !name.chars().any(char::is_control)
                && names.insert(name)
        })
}

fn detect_delimiter(
    file: &mut File,
    expected: &CsvUploadRequest,
    cancel: &AtomicBool,
) -> Result<u8> {
    if let Some(delimiter) = expected.delimiter.byte() {
        return Ok(delimiter);
    }
    let mut probe = Vec::new();
    (&mut *file)
        .take(MAX_RAW_RECORD_BYTES as u64 + 1)
        .read_to_end(&mut probe)
        .map_err(|_| CsvImportError::Integrity)?;
    file.rewind().map_err(|_| CsvImportError::Integrity)?;
    let probe = probe.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&probe);
    let plausible: Vec<u8> = [b',', b'\t', b';']
        .into_iter()
        .filter(|delimiter| {
            // Probe the header only. A one-byte read buffer avoids applying a
            // tentative separator to following records before choosing.
            let input = Input::new(Cursor::new(probe), cancel, *delimiter, probe.len() as u64);
            let mut reader = ::csv::ReaderBuilder::new()
                .delimiter(*delimiter)
                .buffer_capacity(1)
                .from_reader(input);
            reader
                .headers()
                .is_ok_and(|header| header.len() > 1 && valid_header(header))
        })
        .collect();
    match plausible.as_slice() {
        [delimiter] => Ok(*delimiter),
        [] => Ok(b','),
        _ => Err(CsvImportError::AmbiguousDelimiter.into()),
    }
}

#[derive(Debug, Eq, PartialEq)]
struct Scan {
    delimiter: u8,
    fields: Vec<String>,
    rows: u64,
}

fn scan(
    reader: impl Read,
    request: &CsvUploadRequest,
    cancel: &AtomicBool,
    delimiter: u8,
    mut on_row: impl FnMut(u64, &::csv::StringRecord) -> Result<()>,
) -> Result<Scan> {
    let input = Input::new(reader, cancel, delimiter, request.size_bytes);
    let mut reader = ::csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .from_reader(input);
    let header = reader.headers().map_err(|error| csv_error(&error))?;
    if !valid_header(header) {
        return Err(CsvImportError::Header.into());
    }
    let fields = header.iter().map(str::to_owned).collect();
    let mut row = ::csv::StringRecord::new();
    let mut rows = 0;
    while reader
        .read_record(&mut row)
        .map_err(|error| csv_error(&error))?
    {
        rows += 1;
        if rows > MAX_ROWS {
            return Err(CsvImportError::RowLimit.into());
        }
        if row
            .iter()
            .any(|value| value.len() > MAX_ANALYSIS_VALUE_BYTES)
        {
            return Err(CsvImportError::ValueLimit {
                line: row.position().map_or(rows + 1, ::csv::Position::line),
            }
            .into());
        }
        on_row(rows, &row)?;
    }
    let input = reader.into_inner();
    if input.bytes != request.size_bytes
        || !format!("{:x}", input.digest.finalize()).eq_ignore_ascii_case(&request.sha256)
    {
        return Err(CsvImportError::Integrity.into());
    }
    Ok(Scan {
        delimiter,
        fields,
        rows,
    })
}

fn open_staged(path: &Path, bytes: u64) -> Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(|_| CsvImportError::Integrity)?;
    let meta = file.metadata().map_err(|_| CsvImportError::Integrity)?;
    if !meta.is_file() || meta.len() != bytes {
        return Err(CsvImportError::Integrity.into());
    }
    Ok(file)
}

#[derive(SurrealValue)]
struct StagedHead {
    ready: bool,
    rows_written: i64,
}

async fn prepare(
    repo: &Repository,
    owner: &str,
    id: &str,
    revision: &str,
    request: &CsvUploadRequest,
    scan: &Scan,
    auth: Auth<'_>,
) -> Result<StagedHead> {
    let row = rid("analysis_dataset", id);
    run_tx(repo.db(), RetryPolicy::default(), |tx| {
        let row = row.clone();
        async move {
            authorize(&tx, owner, auth).await?;
            let mut output = run(
                &tx,
                tx.query("SELECT ready, rows_written FROM ONLY $row WHERE owner=$owner")
                    .bind(("row", row.clone()))
                    .bind(("owner", owner.to_owned())),
            )
            .await?;
            if let Some(head) = take::<Option<StagedHead>>(&mut output, 0)? {
                return Ok(head);
            }
            let mut output = run(
                &tx,
                tx.query("SELECT VALUE id FROM analysis_dataset WHERE owner=$owner LIMIT $limit")
                    .bind(("owner", owner.to_owned()))
                    .bind(("limit", MAX_CSV_DATASETS as i64)),
            )
            .await?;
            if take::<Vec<RecordId>>(&mut output, 0)?.len() >= MAX_CSV_DATASETS {
                return Err(TxError::Abort(CAPACITY.into()));
            }
            run(
                &tx,
                tx.query(
                    "CREATE $row SET owner=$owner, title=$title, revision=$revision,
                     fields=$fields, row_count=$count, rows_written=0, ready=false,
                     source_hash=$hash, source_bytes=$bytes, delimiter=$delimiter,
                     imported_at=time::now() RETURN NONE",
                )
                .bind(("row", row))
                .bind(("owner", owner.to_owned()))
                .bind(("title", request.title.clone()))
                .bind(("revision", revision.to_owned()))
                .bind(("fields", scan.fields.clone()))
                .bind(("count", scan.rows as i64))
                .bind(("hash", request.sha256.to_ascii_lowercase()))
                .bind(("bytes", request.size_bytes as i64))
                .bind(("delimiter", char::from(scan.delimiter).to_string())),
            )
            .await?;
            Ok(StagedHead {
                ready: false,
                rows_written: 0,
            })
        }
    })
    .await
    .map(|result| result.value)
    .map_err(import_error)
}

#[derive(Clone, SurrealValue)]
struct RowWrite {
    id: RecordId,
    cells: Vec<String>,
}

struct Batch {
    rows: Vec<RowWrite>,
    last: u64,
}

fn stream_batches(
    file: File,
    validated: &Scan,
    request: &CsvUploadRequest,
    cancel: &AtomicBool,
    id: &str,
    already_written: u64,
    output: &mpsc::Sender<Batch>,
    grant: Option<&Grant>,
) -> Result<()> {
    let mut batch = Vec::new();
    let mut retained = 0;
    let mut last = already_written;
    let cpu_limit = || grant.map_or(1_000, Grant::checkpoint_cpu);
    let mut cpu = CpuSlice::start(cpu_limit());
    let streamed = scan(file, request, cancel, validated.delimiter, |number, row| {
        if number.is_multiple_of(MAX_BATCH_ROWS as u64) {
            cpu.checkpoint(cancel, cpu_limit());
        }
        if number > already_written {
            // Charge each String allocation and the record key as well as the
            // UTF-8 payload. One wide row can fit independently of the batch.
            let bytes = 128
                + row
                    .iter()
                    .map(|value| value.len() + std::mem::size_of::<String>())
                    .sum::<usize>();
            if batch.len() >= MAX_BATCH_ROWS || retained + bytes > MAX_BATCH_BYTES {
                output
                    .blocking_send(Batch {
                        rows: std::mem::take(&mut batch),
                        last,
                    })
                    .map_err(|_| CsvImportError::Cancelled)?;
                retained = 0;
            }
            retained += bytes;
            last = number;
            batch.push(RowWrite {
                id: rid("analysis_csv_row", &csv_row_key(id, number)),
                cells: row.iter().map(str::to_owned).collect(),
            });
        }
        Ok(())
    })?;
    cpu.checkpoint(cancel, cpu_limit());
    if &streamed != validated || already_written > streamed.rows {
        return Err(CsvImportError::Integrity.into());
    }
    if !batch.is_empty() {
        output
            .blocking_send(Batch { rows: batch, last })
            .map_err(|_| CsvImportError::Cancelled)?;
    }
    Ok(())
}

async fn save_batch(
    repo: &Repository,
    owner: &str,
    id: &str,
    batch: Batch,
    cancel: &AtomicBool,
) -> Result<()> {
    let batch = Arc::new(batch);
    run_tx(repo.db(), RetryPolicy::default(), |tx| {
        let batch = batch.clone();
        async move {
            if cancel.load(Ordering::Acquire) {
                return Err(TxError::Abort(CANCELLED.into()));
            }
            run(
                &tx,
                tx.query(
                    "LET $head=(SELECT ready, rows_written, row_count FROM ONLY $dataset WHERE owner=$owner);
                     IF $head=NONE OR $head.row_count<$last { THROW 'analysis_csv_checkpoint_invalid'; };
                     IF !$head.ready AND $head.rows_written<$last {
                         IF $head.rows_written!=$previous { THROW 'analysis_csv_checkpoint_gap'; };
                         INSERT INTO analysis_csv_row $rows ON DUPLICATE KEY UPDATE
                             cells=$input.cells RETURN NONE;
                         UPDATE $dataset SET rows_written=$last RETURN NONE;
                     };",
                )
                .bind(("dataset", rid("analysis_dataset", id)))
                .bind(("owner", owner.to_owned()))
                .bind(("last", batch.last as i64))
                .bind(("previous", (batch.last - batch.rows.len() as u64) as i64))
                .bind(("rows", batch.rows.clone())),
            )
            .await?;
            Ok(())
        }
    })
    .await
    .map(|_| ())
    .map_err(import_error)
}

/// Import the companion's own sealed staging file. Preflight verifies the
/// whole file before writes. After a restart, re-uploading exact bytes resumes
/// the bounded row checkpoint; partial data remains invisible.
pub async fn import_csv(
    repo: &Repository,
    owner: &str,
    request: &CsvUploadRequest,
    path: &Path,
    cancel: Arc<AtomicBool>,
    auth: Auth<'_>,
) -> Result<DatasetRef> {
    import_csv_with_resources(repo, owner, request, path, cancel, auth, None).await
}

/// CPU and disk checkpoints for a staged Embedded companion ingestion.
pub async fn import_csv_with_resources(
    repo: &Repository,
    owner: &str,
    request: &CsvUploadRequest,
    path: &Path,
    cancel: Arc<AtomicBool>,
    auth: Auth<'_>,
    grant: Option<Arc<Grant>>,
) -> Result<DatasetRef> {
    request.validate().map_err(|_| CsvImportError::Header)?;
    let _permit = repo
        .try_lock_analysis_import()
        .ok_or(CsvImportError::Capacity)?;
    let (file, validated) = tokio::task::spawn_blocking({
        let path = path.to_owned();
        let request = request.clone();
        let cancel = cancel.clone();
        let grant = grant.clone();
        move || -> Result<(File, Scan)> {
            let mut file = open_staged(&path, request.size_bytes)?;
            let cpu_limit = || grant.as_deref().map_or(1_000, Grant::checkpoint_cpu);
            let mut cpu = CpuSlice::start(cpu_limit());
            let delimiter = detect_delimiter(&mut file, &request, &cancel)?;
            let validated = scan(&mut file, &request, &cancel, delimiter, |number, _| {
                if number.is_multiple_of(MAX_BATCH_ROWS as u64) {
                    cpu.checkpoint(&cancel, cpu_limit());
                }
                Ok(())
            })?;
            cpu.checkpoint(&cancel, cpu_limit());
            file.seek(SeekFrom::Start(0))
                .map_err(|_| CsvImportError::Integrity)?;
            Ok((file, validated))
        }
    })
    .await??;
    let revision = hash(&[
        "csv-v1",
        &request.sha256.to_ascii_lowercase(),
        &validated.delimiter.to_string(),
    ]);
    let id = hash(&["workstation-csv-v1", owner, &revision]);
    if cancel.load(Ordering::Acquire) {
        return Err(CsvImportError::Cancelled.into());
    }
    let head = prepare(repo, owner, &id, &revision, request, &validated, auth).await?;
    if !head.ready {
        let (send, mut batches) = mpsc::channel(2);
        let parser = tokio::task::spawn_blocking({
            let id = id.clone();
            let request = request.clone();
            let cancel = cancel.clone();
            let grant = grant.clone();
            move || {
                stream_batches(
                    file,
                    &validated,
                    &request,
                    &cancel,
                    &id,
                    head.rows_written as u64,
                    &send,
                    grant.as_deref(),
                )
            }
        });
        let mut outcome = Ok(());
        while let Some(batch) = batches.recv().await {
            if let Some(grant) = &grant {
                let path = path.to_owned();
                let minimum = grant
                    .disk_reserve_bytes()
                    .saturating_add(4 * MAX_BATCH_BYTES as u64);
                let available = tokio::task::spawn_blocking(move || {
                    crate::hardware::filesystem_available_bytes(&path)
                })
                .await;
                if !matches!(available, Ok(Some(free)) if free >= minimum) {
                    outcome = Err(CsvImportError::Capacity.into());
                    break;
                }
            }
            if let Err(error) = save_batch(repo, owner, &id, batch, &cancel).await {
                outcome = Err(error);
                break;
            }
        }
        drop(batches);
        let parsed = parser.await?;
        outcome?;
        if let Err(error) = parsed {
            if !matches!(
                error.downcast_ref::<CsvImportError>(),
                Some(CsvImportError::Cancelled)
            ) {
                // The verified source did not survive the second pass. A new
                // attempt must replace every potentially affected staged row.
                repo.db()
                    .query("UPDATE $row SET rows_written=0 WHERE !ready RETURN NONE")
                    .bind(("row", rid("analysis_dataset", &id)))
                    .await?
                    .check()?;
            }
            return Err(error);
        }
    }
    run_tx(repo.db(), RetryPolicy::default(), |tx| {
        let id = id.as_str();
        let cancel = &cancel;
        async move {
            authorize(&tx, owner, auth).await?;
            if cancel.load(Ordering::Acquire) {
                return Err(TxError::Abort(CANCELLED.into()));
            }
            run(
                &tx,
                tx.query(
                    "UPDATE $row SET ready=true, imported_at=time::now()
                     WHERE owner=$owner AND !ready AND rows_written=row_count RETURN NONE",
                )
                .bind(("row", rid("analysis_dataset", id)))
                .bind(("owner", owner.to_owned())),
            )
            .await?;
            csv_dataset_in(&tx, owner, id)
                .await?
                .ok_or_else(|| TxError::Abort("analysis_csv_publish_incomplete".into()))
        }
    })
    .await
    .map(|result| result.value)
    .map_err(import_error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fleetworks_contracts::analysis::CsvDelimiter;

    fn request(bytes: &[u8], delimiter: CsvDelimiter) -> CsvUploadRequest {
        CsvUploadRequest::new(
            "Synthetic".to_owned(),
            format!("{:x}", Sha256::digest(bytes)),
            bytes.len() as u64,
            delimiter,
        )
        .unwrap()
    }

    #[test]
    fn parses_bom_multiline_empty_and_quoted_delimiters() {
        let input = b"\xef\xbb\xbfitem,amount,note\r\none,2,\"a,b\nnext\"\"line\"\r\ntwo,3,\r\n";
        let mut values = Vec::new();
        let result = scan(
            &input[..],
            &request(input, CsvDelimiter::Comma),
            &AtomicBool::new(false),
            b',',
            |id, row| {
                values.push((id, row.iter().map(str::to_owned).collect::<Vec<_>>()));
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(result.fields, ["item", "amount", "note"]);
        assert_eq!(result.rows, 2);
        assert_eq!(values[0].1[2], "a,b\nnext\"line");
        assert_eq!(values[1].1[2], "");
    }

    #[test]
    fn rejects_duplicate_headers_ragged_rows_and_non_utf8() {
        for data in [
            &b"one,one\n1,2\n"[..],
            b"one,two\n1\n",
            b"one,two\n1,\"unclosed\n",
            b"one,two\n1,\"closed\"suffix\n",
            b"one,two\n1,\xff\n",
        ] {
            let error = scan(
                data,
                &request(data, CsvDelimiter::Comma),
                &AtomicBool::new(false),
                b',',
                |_, _| Ok(()),
            )
            .unwrap_err();
            assert!(error.downcast_ref::<CsvImportError>().is_some());
        }
    }

    #[test]
    fn detects_only_unambiguous_separators() {
        use std::io::Write;

        for (bytes, expected) in [
            (&b"one;two\n1;2\n"[..], Some(b';')),
            (b"one\ttwo\n1\t2\n", Some(b'\t')),
            (b"one\nrow\n", Some(b',')),
            (b"one;two,three\n1;2,3\n", None),
        ] {
            let mut file = tempfile::tempfile().unwrap();
            file.write_all(bytes).unwrap();
            file.rewind().unwrap();
            let result = detect_delimiter(
                &mut file,
                &request(bytes, CsvDelimiter::Auto),
                &AtomicBool::new(false),
            );
            assert_eq!(result.ok(), expected);
        }
    }

    #[test]
    fn checks_bounds_cancellation_and_digest() {
        let data = b"id,value\n1,2\n";
        let mut declaration = request(data, CsvDelimiter::Comma);
        declaration.sha256 = "0".repeat(64);
        assert!(matches!(
            scan(
                &data[..],
                &declaration,
                &AtomicBool::new(false),
                b',',
                |_, _| Ok(())
            )
            .unwrap_err()
            .downcast_ref::<CsvImportError>(),
            Some(CsvImportError::Integrity)
        ));
        assert!(matches!(
            scan(
                &data[..],
                &declaration,
                &AtomicBool::new(true),
                b',',
                |_, _| Ok(())
            )
            .unwrap_err()
            .downcast_ref::<CsvImportError>(),
            Some(CsvImportError::Cancelled)
        ));
        let data = format!("id,value\n1,{}\n", "x".repeat(MAX_ANALYSIS_VALUE_BYTES + 1));
        assert!(matches!(
            scan(
                data.as_bytes(),
                &request(data.as_bytes(), CsvDelimiter::Comma),
                &AtomicBool::new(false),
                b',',
                |_, _| Ok(())
            )
            .unwrap_err()
            .downcast_ref::<CsvImportError>(),
            Some(CsvImportError::ValueLimit { line: 2 })
        ));
    }
}
