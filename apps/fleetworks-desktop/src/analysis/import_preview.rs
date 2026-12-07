//! A bounded, advisory header preview. The companion validates the full file.

use std::collections::BTreeSet;
use std::path::PathBuf;

use fleetworks_contracts::analysis::CsvDelimiter;
use fleetworks_contracts::analysis::MAX_ANALYSIS_FIELDS;
use fleetworks_contracts::analysis::MAX_ANALYSIS_FIELD_BYTES;
use tokio::io::AsyncReadExt;

// Account for escaped quotes, delimiters and the optional UTF-8 BOM.
const HEADER_LIMIT: usize = MAX_ANALYSIS_FIELDS * (2 * MAX_ANALYSIS_FIELD_BYTES + 3) + 5;

pub(super) async fn read(path: PathBuf, delimiter: CsvDelimiter) -> Result<Vec<String>, String> {
    let unavailable = "Could not preview the selected file";
    let file = tokio::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .await
        .map_err(|_| unavailable)?;
    if !file.metadata().await.map_err(|_| unavailable)?.is_file() {
        return Err(unavailable.to_owned());
    }
    let mut bytes = Vec::new();
    file.take(HEADER_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(|_| unavailable)?;
    headers(&bytes, delimiter).map_err(str::to_owned)
}

fn candidate(bytes: &[u8], delimiter: u8) -> Option<Vec<String>> {
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .from_reader(bytes);
    let names: Vec<_> = reader.headers().ok()?.iter().map(str::to_owned).collect();
    let mut seen = BTreeSet::new();
    if names.is_empty()
        || names.len() > MAX_ANALYSIS_FIELDS
        || names.iter().any(|name| {
            name.trim().is_empty()
                || name.len() > MAX_ANALYSIS_FIELD_BYTES
                || name.chars().any(char::is_control)
                || !seen.insert(name)
        })
    {
        return None;
    }
    let consumed = usize::try_from(reader.position().byte()).ok()?;
    (consumed <= HEADER_LIMIT).then_some(names)
}

fn headers(bytes: &[u8], delimiter: CsvDelimiter) -> Result<Vec<String>, &'static str> {
    let resolved = match delimiter.byte() {
        Some(delimiter) => candidate(bytes, delimiter),
        None => {
            let mut plausible = [b',', b'\t', b';'].into_iter().filter_map(|delimiter| {
                candidate(bytes, delimiter).filter(|names| names.len() > 1)
            });
            match (plausible.next(), plausible.next()) {
                (Some(_), Some(_)) => return Err("Choose a delimiter to preview columns"),
                (Some(names), None) => Some(names),
                _ => candidate(bytes, b','),
            }
        }
    };
    resolved.ok_or("Could not preview a valid header")
}

#[cfg(test)]
mod tests {
    use fleetworks_contracts::analysis::CsvDelimiter;

    #[test]
    fn preview_uses_only_the_bounded_header_and_respects_delimiters() {
        let csv = b"\xef\xbb\xbfevent_time,carrier,\"duration, minutes\"\nnot,a,valid,row";
        assert_eq!(
            super::headers(csv, CsvDelimiter::Auto).expect("valid CSV header"),
            ["event_time", "carrier", "duration, minutes"]
        );
        assert!(super::headers(b"time,region;duration\n", CsvDelimiter::Auto).is_err());
        assert_eq!(
            super::headers(b"time,region;duration\n", CsvDelimiter::Semicolon)
                .expect("explicit delimiter"),
            ["time,region", "duration"]
        );
        assert!(super::headers(b"region,region\n", CsvDelimiter::Auto).is_err());
    }
}
