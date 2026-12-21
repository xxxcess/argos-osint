//! Shared, presentation-only controls for guided investigations.

pub(crate) mod review;

use chrono::DateTime;
use chrono::Local;
use rune::El;
use rune_kit::Kit;

use crate::theme;
use crate::views;

/// Display an instant in the workstation's time zone. Never shift date-only buckets.
pub(crate) fn local_time(ms: i64) -> String {
    DateTime::from_timestamp_millis(ms).map_or_else(
        || "Time unavailable".to_owned(),
        |instant| {
            instant
                .with_timezone(&Local)
                .format("%b %-d, %Y · %-I:%M:%S %p")
                .to_string()
        },
    )
}

pub(crate) fn evidence(content: El, kit: &Kit) -> El {
    rune::col()
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .padding(10.0)
        .radius(8.0)
        .border(1.0, kit.c.border_base)
        .role("group")
        .label("Supporting evidence")
        .child(views::line("Evidence", kit).color(theme::hex(theme::ACCENT)))
        .child(content)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_follow_the_local_clock_and_handle_invalid_instants() {
        let now = Local::now();
        assert_eq!(
            local_time(now.timestamp_millis()),
            now.format("%b %-d, %Y · %-I:%M:%S %p").to_string()
        );
        assert_eq!(local_time(i64::MAX), "Time unavailable");
    }
}
