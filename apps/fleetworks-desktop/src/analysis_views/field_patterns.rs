//! Explore the CSV profile immediately, before the user requests a lens.
//! Only field summaries are available here. Row evidence belongs to a publication.

use fleetworks_contracts::analysis::DatasetKey;
use fleetworks_contracts::analysis::DatasetProfile;
use fleetworks_contracts::analysis::RunStatus;
use fleetworks_ui::discovery::{self, Observation, Session};
use rune::{El, Tx};
use rune_kit::Kit;
use sha2::{Digest, Sha256};

use crate::accessibility::ViewPreferences;
use crate::analysis::DataPage;
use crate::app::{Load, State};
use crate::cloud::{Signal, Source};
use crate::icons;
use crate::ui_components::ActionButton;
use crate::views::quiet;

const TOGGLE: &str = "analysis-field-patterns";
const LIMIT: usize = 256;

fn scope(state: &State) -> Option<(&DatasetProfile, String)> {
    let analysis = &state.analysis;
    let Load::Ready(source) = &analysis.profile else {
        return None;
    };
    let Load::Ready(profile) = &analysis.workspace else {
        return None;
    };
    let selected = analysis.scope.as_ref()?;
    if !state.analysis_supported()
        || analysis.data != Some(DataPage::Profile)
        || analysis.exploration.as_ref().is_some_and(|e| e.open)
        || analysis.laboratory_open()
        || analysis.guide_step != 0
        || !matches!(source.key, DatasetKey::Csv { .. })
        || source.key != selected.dataset
        || source.revision != selected.revision
        || profile.status != RunStatus::Completed
        || profile.rows_profiled == 0
        || profile.columns.len() < 2
    {
        return None;
    }
    let owner = state.analysis_source_pin(selected)?;
    let columns = &profile.columns[..profile.columns.len().min(LIMIT)];
    let key = (owner, &profile.job_id, profile.rows_profiled, columns);
    let bytes = serde_json::to_vec(&key).ok()?;
    Some((profile, format!("{:x}", Sha256::digest(bytes))))
}

fn fields(profile: &DatasetProfile, pin: &str, coverage: bool) -> Vec<Observation> {
    profile
        .columns
        .iter()
        .take(LIMIT)
        .enumerate()
        .filter_map(|(index, column)| {
            let present = profile.rows_profiled.checked_sub(column.missing)?;
            let (kind, value) = if coverage {
                ("Present values", present)
            } else {
                ("Minimum distinct values", column.distinct_at_least)
            };
            Some(Observation {
                id: format!("{pin}-{index}"),
                label: column.name.clone(),
                kind: kind.into(),
                detail: format!(
                    "{present} present · {} missing · ≥{} distinct",
                    column.missing, column.distinct_at_least
                ),
                value: Some(value as f64),
                evidence: if coverage {
                    discovery::Evidence::Present(value)
                } else {
                    discovery::Evidence::DistinctMinimum(value)
                },
                ..Default::default()
            })
        })
        .collect()
}

fn access(state: &mut State) -> Option<&mut Session> {
    let (_, pin) = scope(state)?;
    state.analysis.field_patterns.edit(pin)
}

fn inspect(state: &mut State, id: &str, tx: &mut Tx) {
    let Some((profile, pin)) = scope(state) else {
        return;
    };
    let Some(index) = id
        .strip_prefix(&pin)
        .and_then(|suffix| suffix.strip_prefix('-'))
        .and_then(|index| index.parse::<usize>().ok())
        .filter(|&i| i < profile.columns.len().min(LIMIT))
    else {
        return;
    };
    if state.analysis.field_patterns.collapsed || state.analysis.product_modal.is_some() {
        return;
    }
    state.analysis.guide_field = index;
    state.analysis.guide_step = 1;
    state.analysis.field_opener = Some(if tx.focused() == Some("discovery-match-source") {
        "discovery-match-source"
    } else {
        "discovery-source"
    });
    state.cloud.record(
        Source::Studio,
        Signal::Process,
        "Inspecting field coverage",
        1,
        state.clock,
    );
    tx.focus("analysis-guide-back", tx.focus_visible());
    tx.scroll_into_view("analysis-guide-back");
}

pub(super) fn panel(
    state: &State,
    width: f32,
    preferences: ViewPreferences,
    kit: &Kit,
) -> Option<El> {
    let (profile, pin) = scope(state)?;
    let view = &state.analysis.field_patterns;
    let label = if view.collapsed {
        "Show field patterns"
    } else {
        "Hide field patterns"
    };
    let button = ActionButton::new(label)
        .key(TOGGLE)
        .icon(&icons::OBSERVE)
        .on_press(|s: &mut State| {
            let view = &mut s.analysis.field_patterns;
            view.collapsed = !view.collapsed;
        })
        .build(kit, preferences, None)
        .expanded(!view.collapsed);
    let mut body = rune::col().w_full().min_w(0.0).gap(8.0).child(button);
    if !view.collapsed {
        let columns = &profile.columns[..profile.columns.len().min(LIMIT)];
        let coverage = columns.iter().any(|c| c.missing != columns[0].missing);
        let metric = if coverage {
            "coverage"
        } else {
            "minimum distinct counts"
        };
        let rows = fields(profile, &pin, coverage);
        if rows.len() < 2 {
            return None;
        }
        body = body
            .child(
                quiet(
                    format!(
                        "Interactive patterns comparing {metric} across {} of {} fields \
                         ({} profiled rows). Similar counts do not imply the same values. \
                         Live activity stays in the right rail.",
                        rows.len(),
                        profile.columns.len(),
                        profile.rows_profiled
                    ),
                    kit,
                )
                .wrap(),
            )
            .child(discovery::view::<State>(
                view.current(&pin).unwrap_or(&Session::default()),
                rows,
                width,
                kit,
                access,
                inspect,
            ));
    }
    Some(body)
}
