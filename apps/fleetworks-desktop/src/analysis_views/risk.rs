//! Advisory allocation only. Never report a proposed probe as an observation.
use fleetworks_contracts::analysis::{
    AnalysisRun, CoverageMethod, SelectionReceipt, Stage, Verification,
};
use rune::El;
use rune_kit::Kit;

use crate::theme::StatusTone;
use crate::views::quiet;

// A 100-slot projection of the protected allocator. Here pressure is the
// measured fraction left outside the analysis coverage. No synthetic BBK cues.
fn reserve(examined: u64, total: u64) -> Option<u8> {
    if total == 0 || examined > total {
        return None;
    }
    let denominator = u128::from(total);
    let scaled = 20 * u128::from(total - examined);
    let whole = scaled / denominator;
    let twice = 2 * (scaled % denominator);
    let up = twice > denominator || (twice == denominator && whole % 2 == 1);
    u8::try_from(10 + whole + u128::from(up)).ok()
}

pub(super) fn view(
    run: &AnalysisRun,
    _selection: Option<&SelectionReceipt>,
    kit: &Kit,
) -> Option<El> {
    let coverage = run
        .receipts
        .iter()
        .rev()
        .find(|r| r.stage == Stage::Analyze)?
        .coverage?;
    if !matches!(
        coverage.method,
        CoverageMethod::Sample | CoverageMethod::Window
    ) {
        return None;
    }
    let total = coverage.total_rows?;
    let protected = reserve(coverage.rows_examined, total)?;
    if coverage.rows_examined == total {
        return None;
    }
    let uncertain = run
        .findings
        .iter()
        .filter(|f| {
            matches!(
                f.verification,
                Verification::Estimated | Verification::Inferred
            )
        })
        .count();
    let focus = 100 - protected;
    let label = if uncertain > 0 {
        format!("Review {uncertain} estimated or inferred findings")
    } else {
        "Review gaps in source coverage".to_owned()
    };
    let mut bar = rune::row()
        .w_full()
        .h(4.0)
        .radius(2.0)
        .child(rune::el().grow(10.0).h(4.0).fill(StatusTone::Warn.fg()));
    if protected > 10 {
        bar = bar.child(
            rune::el()
                .grow(f32::from(protected - 10))
                .h(4.0)
                .fill(StatusTone::Accent.fg()),
        );
    }
    bar = bar.child(
        rune::el()
            .grow(f32::from(focus))
            .h(4.0)
            .fill(kit.c.layer_02),
    );
    Some(rune::col().key("studio-coverage-plan").w_full().min_w(0.0).gap(4.0)
         .child(quiet(format!("Coverage preview · {label}"),kit).wrap())
         .child(bar.a11y_hidden())
         .child(quiet(format!("Suggested next checks · {protected}% exploration (10% minimum) · {focus}% follow-up"),kit).wrap()))
}

#[cfg(test)]
mod tests {
    use super::reserve;
    #[test]
    fn coverage_bounds_and_half_even() {
        assert_eq!(reserve(0, 0), None);
        assert_eq!(reserve(8, 7), None);
        assert_eq!(reserve(0, u64::MAX), Some(30));
        assert_eq!(reserve(2, 4), Some(20));
        assert_eq!(reserve(39, 40), Some(10));
        assert_eq!(reserve(37, 40), Some(12));
        assert_eq!(reserve(100, 100), Some(10));
    }
}
