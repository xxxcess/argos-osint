//! Discovery over the bounded observations in the current Studio publication.

use chrono::DateTime;
use chrono::NaiveDate;
use fleetworks_contracts::analysis::AnalysisExploration;
use fleetworks_contracts::analysis::ChartData;
use fleetworks_contracts::analysis::ChartKind;
use fleetworks_contracts::analysis::FindingData;
use fleetworks_contracts::analysis::GraphEdgeKind;
use fleetworks_ui::discovery;
use fleetworks_ui::discovery::Observation;
use fleetworks_ui::discovery::Session;
use rune::El;
use rune::Tx;
use rune_kit::Kit;
use sha2::Digest;
use sha2::Sha256;

use crate::accessibility::ViewPreferences;
use crate::analysis::exploration::stage_findings;
use crate::analysis::exploration::Phase;
use crate::app::State;
use crate::cloud;
use crate::icons;
use crate::ui_components::ActionButton;
use crate::views::quiet;

const TOGGLE: &str = "analysis-studio-discovery";
const LIMIT: usize = 256;

struct Source {
    observation: Observation,
    finding: usize,
    mark: Option<usize>,
}

fn line_time(label: &str) -> Option<i64> {
    // A mark position is a bucket index, never a wall clock.
    if let Ok(date) = DateTime::parse_from_rfc3339(label) {
        return Some(date.timestamp_millis());
    }
    let date = NaiveDate::parse_from_str(label, "%Y-%m-%d").ok()?;
    Some(date.and_hms_opt(0, 0, 0)?.and_utc().timestamp_millis())
}

// Preserve series and bucket boundaries. Rates, ranges and paired marks
// need their own explanations, so only describe their group here.
fn chart_evidence(chart: &ChartData, finding: usize, index: usize) -> Option<discovery::Evidence> {
    let mark = chart.marks.get(index)?;
    let kind = chart.kind;
    let simple = matches!(kind, ChartKind::Line | ChartKind::Bars | ChartKind::Dots);
    if !simple
        || mark.bounds.is_some()
        || mark.comparison.is_some()
        || mark.denominator.is_some()
        || chart.unit.contains('%')
        || chart.unit.to_ascii_lowercase().contains("percent")
    {
        return None;
    }
    Some(discovery::Evidence::Chart {
        finding,
        section: mark.section.clone(),
        unit: chart.unit.clone(),
        line: chart.kind == ChartKind::Line,
        position: mark.position,
    })
}

fn sources(snapshot: &AnalysisExploration, pin: &str) -> Vec<Source> {
    let mut result = Vec::new();
    for (index, finding) in stage_findings(snapshot, Phase::Publish) {
        if result.len() >= LIMIT {
            break;
        }
        // Legacy findings may have no ID. Bind the selection to the original data and
        // evidence as well as its position, even for repeated labels or identical rows.
        let Ok(bytes) = serde_json::to_vec(finding) else {
            continue;
        };
        let prefix = format!("{pin}-{index}-{:x}", Sha256::digest(bytes));
        let remaining = LIMIT - result.len();
        let mut push = |mark: Option<usize>, label, kind, detail, at_ms, identity, value| {
            let evidence = mark
                .and_then(|i| chart_evidence(finding.chart.as_ref()?, index, i))
                .unwrap_or_default();
            result.push(Source {
                observation: Observation {
                    id: format!("{prefix}-{}", mark.unwrap_or_default()),
                    label,
                    kind,
                    detail,
                    at_ms,
                    identity,
                    value,
                    evidence,
                },
                finding: index,
                mark,
            });
        };
        // A chart and its backing table describe the same observations. Use the mark
        // index expected by select_analysis_product_mark, not its optional table row.
        match (&finding.chart, &finding.data) {
            (Some(chart), _) if !chart.marks.is_empty() => {
                let axis = chart.x_label.as_deref().unwrap_or(&finding.title);
                let kind = format!("{axis} · {}", chart.unit);
                for (i, mark) in chart.marks.iter().take(remaining).enumerate() {
                    let measure = mark.comparison.as_ref().map_or_else(
                        || mark.value.to_string(),
                        |before| format!("{before} → {}", mark.value),
                    );
                    let at_ms = if chart.kind == ChartKind::Line {
                        line_time(&mark.label)
                    } else {
                        None
                    };
                    let identity = match mark.evidence.as_slice() {
                        [id] => Some(format!("row {id}")),
                        _ => None,
                    };
                    push(
                        Some(i),
                        mark.label.clone(),
                        kind.clone(),
                        format!("{} · {measure} {}", finding.title, chart.unit),
                        at_ms,
                        identity,
                        mark.value.as_f64(),
                    );
                }
            }
            (None, Some(FindingData::Table { columns, rows })) if !rows.is_empty() => {
                let group = snapshot.run.scope.group_field.as_ref();
                let column = columns.iter().position(|name| Some(name) == group);
                for (i, row) in rows.iter().take(remaining).enumerate() {
                    let detail = columns
                        .iter()
                        .zip(row)
                        .map(|(key, value)| format!("{key} {value}"))
                        .collect::<Vec<_>>()
                        .join(" · ");
                    let identity = column
                        .and_then(|column| row.get(column))
                        .filter(|value| !value.is_empty())
                        .map(|value| format!("group {value}"));
                    let label = row
                        .first()
                        .cloned()
                        .unwrap_or_else(|| format!("Row {}", i + 1));
                    push(
                        Some(i),
                        label,
                        finding.title.clone(),
                        detail,
                        None,
                        identity,
                        None,
                    );
                }
            }
            (None, Some(FindingData::Graph { nodes, edges })) if !edges.is_empty() => {
                for (i, edge) in edges.iter().take(remaining).enumerate() {
                    let kind = match edge.kind {
                        GraphEdgeKind::Recorded => "Recorded link",
                        GraphEdgeKind::SharedAttribute => "Shared attribute",
                        GraphEdgeKind::Candidate => "Candidate link",
                        _ => "Relationship",
                    };
                    push(
                        Some(i),
                        super::graph_edge_label(nodes, edge),
                        kind.to_owned(),
                        finding.title.clone(),
                        None,
                        Some(format!("graph {} · {}", index + 1, edge.from)),
                        None,
                    );
                }
            }
            _ => push(
                None,
                finding.title.clone(),
                finding.lens.unwrap_or(snapshot.run.lens).label().to_owned(),
                finding.detail.clone(),
                None,
                None,
                None,
            ),
        }
    }
    result
}

fn access(state: &mut State) -> Option<&mut Session> {
    let (_, pin) = state.studio_discovery()?;
    let studio = &mut state.analysis.exploration.as_mut()?.studio;
    studio.discovery.edit(pin)
}

fn open_source(state: &mut State, id: &str, tx: &mut Tx) {
    if state.analysis.product_modal.is_some() || access(state).is_none() {
        return;
    }
    let Some((snapshot, pin)) = state.studio_discovery() else {
        return;
    };
    let Some(source) = sources(snapshot, &pin)
        .into_iter()
        .find(|source| source.observation.id == id)
    else {
        return;
    };
    let opener = tx
        .focused()
        .filter(|key| key.starts_with("discovery-"))
        .unwrap_or(TOGGLE)
        .to_owned();
    state.show_exploration_product(&opener, tx);
    if state.analysis.product_modal.is_none() {
        return;
    }
    state.cloud.record(
        cloud::Source::Studio,
        cloud::Signal::Process,
        "Inspecting pattern evidence",
        1,
        state.clock,
    );
    if let Some(mark) = source.mark {
        state.select_analysis_product_mark(source.finding, mark, tx);
    } else {
        state.select_analysis_product_evidence(source.finding, tx);
    }
}

fn toggle(state: &mut State, tx: &mut Tx) {
    if state.studio_discovery().is_none() {
        return;
    }
    let Some(exploration) = &mut state.analysis.exploration else {
        return;
    };
    let collapsed = &mut exploration.studio.discovery.collapsed;
    *collapsed = !*collapsed;
    tx.focus(TOGGLE, tx.focus_visible());
    tx.scroll_into_view(TOGGLE);
}

pub(super) fn panel(
    state: &State,
    width: f32,
    preferences: ViewPreferences,
    kit: &Kit,
) -> Option<El> {
    let (snapshot, pin) = state.studio_discovery()?;
    if stage_findings(snapshot, Phase::Publish).is_empty() {
        return None;
    }
    let exploration = state.analysis.exploration.as_ref()?;
    let studio = &exploration.studio;
    if exploration
        .review_phase
        .is_some_and(|p| p != Phase::Publish)
        || studio.intelligence_panel.is_some()
        || studio.product_family.is_some()
        || studio.guide.open
        || studio.focus
        || studio.evidence_opener.is_some()
    {
        return None;
    }
    let view = &studio.discovery;
    let label = if view.collapsed {
        "Show patterns"
    } else {
        "Hide patterns"
    };
    let button = ActionButton::new(label)
        .key(TOGGLE)
        .icon(&icons::OBSERVE)
        .on_press_tx(toggle)
        .build(kit, preferences, None)
        .expanded(!view.collapsed);
    let mut body = rune::col().w_full().min_w(0.0).gap(8.0).child(button);
    if !view.collapsed {
        let rows = sources(snapshot, &pin)
            .into_iter()
            .map(|source| source.observation)
            .collect();
        body = body
            .on_key(|state: &mut State, event, tx| {
                if event.key != rune::Key::Escape || event.mods != rune::Mods::default() {
                    return false;
                }
                if !tx.key_repeat() {
                    toggle(state, tx);
                }
                true
            })
            .child(
                quiet(
                    format!(
                        "Interactive patterns over up to {LIMIT} published marks, rows, links \
                         and findings from this lens. One mark can summarize many records. \
                         Live activity stays in the right rail."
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
                open_source,
            ));
    }
    Some(body)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::sources;
    use super::LIMIT;

    #[test]
    fn studio_discovery_weather_distinguishes_dated_readings_from_aggregates() {
        let csv = include_str!("../../../../../tools/dataset-evaluation/snapshots/weather.csv");
        let mut state = crate::tests::registered_fixture();
        assert!(state.seed_weather_fixture("discovery", csv));
        let (snapshot, pin) = state.studio_discovery().unwrap();
        let rows = sources(snapshot, &pin);
        assert_eq!(rows.len(), 12 + 15 + 4 + 25);
        let dated: Vec<_> = rows
            .iter()
            .filter(|row| row.observation.at_ms.is_some())
            .collect();
        assert_eq!(dated.len(), 25);
        let last = dated.last().unwrap();
        assert_eq!(last.observation.label, "2015-12-28");
        assert_eq!(last.observation.value, Some(1.5));
        assert_eq!(last.mark, Some(24));
        assert!(super::access(&mut state).is_some());
        state.registration.context = None;
        assert!(super::access(&mut state).is_none());
    }

    #[test]
    fn studio_discovery_binds_unique_observations_to_the_published_source() {
        let mut state = crate::tests::registered_fixture();
        assert!(state.seed_analysis_fixture("exploration-publish"));
        let (snapshot, pin) = state.studio_discovery().unwrap();
        let mut snapshot = snapshot.clone();
        let rows = sources(&snapshot, &pin);
        assert_eq!(rows.len(), 2, "chart and backing table should count once");
        let first = &rows[0].observation;
        assert_eq!(first.label, "2026-08-17");
        assert_eq!(first.identity.as_deref(), Some("row csv-7"));
        assert_eq!(first.value, Some(54.0));
        let week = 7 * 24 * 60 * 60 * 1000;
        assert_eq!(
            rows[1].observation.at_ms.unwrap() - first.at_ms.unwrap(),
            week
        );
        assert_ne!(sources(&snapshot, "other")[0].observation.id, first.id);

        let chart = snapshot.run.findings[0].chart.as_mut().unwrap();
        chart.marks[0].label = "Week 1".into();
        chart.marks = vec![chart.marks[0].clone(); LIMIT + 1];
        let repeated = sources(&snapshot, &pin);
        assert_eq!(repeated.len(), LIMIT);
        assert!(repeated.iter().all(|row| row.observation.at_ms.is_none()));
        let ids: HashSet<_> = repeated.iter().map(|row| &row.observation.id).collect();
        assert_eq!(ids.len(), LIMIT);
        assert!(!ids.contains(&first.id));
    }
}
