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

/// Decimal units match the traffic charts. Retain exact bytes for small files.
pub(crate) fn size(bytes: u64) -> String {
    if bytes < 1_000 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = "B";
    for next in ["KB", "MB", "GB", "TB", "PB", "EB"] {
        if value < 999.995 {
            break;
        }
        unit = next;
        value /= 1_000.0;
    }
    let number = format!("{value:.2}");
    let number = number.trim_end_matches('0').trim_end_matches('.');
    format!("{number} {unit}")
}

/// A read-only orientation cue. Navigation stays with the surface's own guarded actions.
pub(crate) fn steps(labels: &[&str], active: usize, kit: &Kit) -> El {
    let mut row = rune::row()
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .flex_wrap()
        .role("group")
        .label("Guided analysis");
    for (index, label) in labels.iter().enumerate() {
        let text = format!("{} · {label}", index + 1);
        let step = if index == active {
            views::line(text, kit)
                .color(theme::hex(theme::ACCENT))
                .label(format!("Current step, {label}"))
        } else {
            views::quiet(text, kit)
        };
        row = row.child(step.wrap_anywhere());
    }
    row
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
    fn sizes_use_decimal_units_and_handle_rollover() {
        for (bytes, expected) in [
            (0, "0 B"),
            (999, "999 B"),
            (1_000, "1 KB"),
            (999_999, "1 MB"),
            (1_250_000, "1.25 MB"),
            (2_500_000_000, "2.5 GB"),
        ] {
            assert_eq!(size(bytes), expected);
        }
    }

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
