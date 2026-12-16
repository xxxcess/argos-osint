//! Keep Studio interpretation local to the current request or durable delivery.
use fleetworks_contracts::analysis::StudioDecoding;
use std::future::Future;

tokio::task_local! {
    static MODE: StudioDecoding;
}

/// Existing callers and legacy checkpoints retain baseline behavior.
#[must_use]
pub fn decoding() -> StudioDecoding {
    MODE.try_with(|mode| *mode).unwrap_or_default()
}

/// Bind the decoder while polling this operation, including after a yield.
pub async fn with_decoding<T>(mode: StudioDecoding, work: impl Future<Output = T>) -> T {
    MODE.scope(mode, work).await
}

/// Carry a pinned mode into a blocking worker without changing other tasks.
pub fn decode_sync<T>(mode: StudioDecoding, work: impl FnOnce() -> T) -> T {
    MODE.sync_scope(mode, work)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::{date_time, numeric};
    use StudioDecoding::*;

    #[tokio::test]
    async fn nested_and_concurrent_decoders_restore_their_original_scope() {
        let check = |mode, calendar, numeric_enabled| {
            with_decoding(mode, async move {
                tokio::task::yield_now().await;
                assert_eq!(date_time("2026-10-19 08:15:30").is_some(), calendar);
                assert_eq!(
                    numeric("1,234.50"),
                    if numeric_enabled { Some(1234.5) } else { None }
                );
                assert_eq!(date_time("03/04/2026"), None);
                for ambiguous in ["1,234", "1.234,50", "$1,234.00", "1,234.00%", "+-1,234.00"] {
                    assert_eq!(numeric(ambiguous), None);
                }
                assert_eq!(numeric("1e2"), Some(100.0));
                assert_eq!(decode_sync(Baseline, decoding), Baseline);
                assert_eq!(decoding(), mode);
            })
        };
        tokio::join!(
            check(Calendar, true, false),
            check(Numeric, false, true),
            check(CalendarNumeric, true, true),
            check(Baseline, false, false),
        );
        assert_eq!(decoding(), Baseline);
    }
}
