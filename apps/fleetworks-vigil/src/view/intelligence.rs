use fleetworks_contracts::watch::check::CorrelationRecheck;
use fleetworks_contracts::watch::intelligence::{
    BehaviorReceipt, CorrelationClass, IntelligenceFrame, Measurement,
};
use fleetworks_contracts::watch::sources::{SourceCatalog, SourceKind};
use fleetworks_contracts::watch::{Snapshot, WindowReply};
use rune::El;

use super::{
    badge, button, hex, label, note, observation_link, panel, row, split, stack, stamp, title,
};
use super::{WatchState, CARD_EDGE, MINT, STATUS_WARN, TEXT_PRIMARY, TEXT_SECONDARY};

pub(super) use fleetworks_contracts::watch::intelligence::Domain;

pub(super) fn source_choices(state: &WatchState, catalog: &SourceCatalog) -> El {
    let mut body = stack()
        .child(note("Select the sources Vigil can observe in this workspace. Files and Network access in Venture apply to these choices."))
        .child(note("Vigil retains up to 8,192 observations and up to 256 warnings for the registered workspace."));
    for (kind, coverage) in catalog.entries() {
        let enabled = state.source_draft.enabled(kind);
        let needs_metadata = kind.reads_content() && !state.source_draft.file_metadata;
        let status = if !coverage.is_supported() {
            coverage.availability.label()
        } else if !state.source_allowed(kind) {
            "Disabled in Venture Settings"
        } else if needs_metadata {
            "Requires file revisions"
        } else if enabled {
            "Selected"
        } else {
            "Off"
        };
        let timing = kind.sampling_interval_ms().map_or_else(
            || match kind {
                SourceKind::RegisteredRequests => "On registered send attempts".to_owned(),
                _ => "Unavailable".to_owned(),
            },
            |interval| format!("Every {} s", interval / 1000),
        );
        let mut entry = stack()
            .gap(5.0)
            .py(9.0)
            .border_sides([1.0, 0.0, 0.0, 0.0], hex(CARD_EDGE))
            .child(label(kind.label(), TEXT_PRIMARY))
            .child(note(format!("{status} · {timing} · {}", kind.scope())))
            .child(note(format!("Retains {}", kind.retained_fields())));
        if kind.reads_content() {
            entry = entry.child(label("Reads file contents", STATUS_WARN));
        }
        if coverage.is_supported() && state.source_allowed(kind) && !needs_metadata {
            let caption = format!(
                "{} {}",
                if enabled { "Turn off" } else { "Select" },
                kind.label()
            );
            entry = entry.child(
                button(
                    &format!("watch-source-{kind:?}"),
                    &caption,
                    move |state, _| {
                        state.toggle_source(kind);
                    },
                )
                .self_start(),
            );
        }
        body = body.child(entry);
    }
    body
}

pub(super) fn coverage(state: &WatchState, reply: &WindowReply, detailed: bool) -> Option<El> {
    let catalog = reply.snapshot.source_catalog.as_ref()?;
    let mut body = panel()
        .key("watch-source-coverage")
        .child(title("Monitoring sources"));
    for (kind, coverage) in catalog.entries() {
        if !detailed && !matches!(kind, SourceKind::FileMetadata | SourceKind::Interfaces) {
            continue;
        }
        let mut status = coverage.availability.label().to_owned();
        if let Some(at) = coverage.sampled_at_ms {
            status.push_str(&format!(" · {}", stamp(at)));
        }
        if coverage.gap_count > 0 {
            status.push_str(&format!(" · {} gaps", coverage.gap_count));
        }
        body = body.child(
            row()
                .child(label(kind.label(), TEXT_PRIMARY))
                .child(note(status)),
        );
    }
    if let Some(frame) = &reply.snapshot.intelligence {
        body = body.child(note(frame.correlation.reason.label()));
        if !detailed
            && (!frame.file_coverage.is_measured() || !frame.network_coverage.is_measured())
        {
            for receipt in frame
                .behavior
                .iter()
                .filter(|item| item.state.needs_review())
                .take(2)
            {
                let domain = match receipt.domain {
                    Domain::Files => "File behavior",
                    Domain::Network => "Network behavior",
                    _ => continue,
                };
                let mut finding = row().child(label(
                    format!("{domain} · {}", receipt.state.label()),
                    STATUS_WARN,
                ));
                if let Some(id) = receipt.observation_ids.first() {
                    finding = finding.child(observation_link(
                        &format!("watch-coverage-observation-{id}"),
                        &format!("Review observation #{id}"),
                        *id,
                    ));
                }
                body = body.child(finding);
            }
        }
    } else if reply.snapshot.enabled {
        body = body.child(note(
            "Comparable source coverage is unavailable for this session.",
        ));
    }
    if state.can_edit_sources() {
        body = body.child(
            button(
                "watch-review-sources",
                "Review monitoring sources",
                |state, tx| state.review_sources("watch-review-sources", tx),
            )
            .self_start(),
        );
    }
    Some(body)
}

pub(super) fn behavior(snapshot: &Snapshot, domain: Domain) -> Option<El> {
    snapshot.source_catalog.as_ref()?;
    let (title_text, coverage_note) = if domain == Domain::Files {
        ("File behavior", "Comparable selected-root revision samples")
    } else {
        (
            "Network behavior",
            "Per-interface rates · Device totals have no application attribution",
        )
    };
    let mut body = panel()
        .key("watch-behavior")
        .child(title(title_text))
        .child(note(coverage_note));
    let Some(frame) = &snapshot.intelligence else {
        let status = if snapshot.enabled {
            "Waiting for source coverage."
        } else {
            "Monitoring is off."
        };
        return Some(body.child(note(status)));
    };
    let coverage = if domain == Domain::Files {
        frame.file_coverage
    } else {
        frame.network_coverage
    };
    body = body.child(note(coverage.label()));
    for receipt in frame
        .behavior
        .iter()
        .filter(|receipt| receipt.domain == domain)
    {
        body = body.child(behavior_receipt(receipt));
    }
    Some(body)
}

fn behavior_receipt(receipt: &BehaviorReceipt) -> El {
    let mut card = stack()
        .padding(10.0)
        .border(1.0, hex(CARD_EDGE))
        .radius(8.0)
        .child(label(&receipt.label, TEXT_PRIMARY))
        .child(label(
            receipt.state.label(),
            if receipt.state.needs_review() {
                STATUS_WARN
            } else {
                TEXT_SECONDARY
            },
        ))
        .child(note(format!(
            "{} to {}",
            stamp(receipt.from_ms),
            stamp(receipt.through_ms)
        )))
        .child(note(format!(
            "Baseline · {} comparable intervals · {} required",
            receipt.baseline.prior_intervals, receipt.baseline.required_intervals
        )));
    for measurement in &receipt.measurements {
        card = card.child(measurement_view(measurement));
    }
    if let Some(id) = receipt.observation_ids.first() {
        let key = format!("watch-behavior-{}-{id}", receipt.subject_id);
        card = card.child(observation_link(&key, "Review observations", *id).self_start());
    }
    card
}

fn measurement_view(measurement: &Measurement) -> El {
    let value = format!("{} · {}", measurement.metric.label(), measurement.rate);
    let Some(band) = measurement.band else {
        return note(value);
    };
    let scale = band.upper.max(measurement.rate).max(1) as f64;
    let fraction = |value: u64| (value as f64 / scale) as f32;
    let band_value = format!(
        "Baseline {}–{} · Typical {}",
        band.lower, band.upper, band.center
    );
    let band_visual = rune::row()
        .w_full()
        .h(9.0)
        .radius(4.0)
        .fill(hex("#223642"))
        .child(rune::el().w_frac(fraction(band.lower)))
        .child(
            rune::el()
                .w_frac(fraction(band.upper.saturating_sub(band.lower)))
                .h_full()
                .fill(hex("#2F625D")),
        )
        .a11y_hidden();
    let measured = rune::row().w_full().h(3.0).a11y_hidden().child(
        rune::el()
            .w_frac(fraction(measurement.rate))
            .min_w(2.0)
            .h_full()
            .fill(hex(MINT)),
    );
    stack()
        .gap(3.0)
        .child(note(value))
        .child(band_visual)
        .child(measured)
        .child(note(band_value))
}

pub(super) fn correlation(frame: &IntelligenceFrame, width: f32) -> El {
    let outcome = &frame.correlation;
    let classification = match outcome.class {
        CorrelationClass::Routine => "Activity within observed bands",
        CorrelationClass::FileOnly => "File deviation",
        CorrelationClass::NetworkOnly => "Network deviation",
        CorrelationClass::Independent => "Independent deviations",
        CorrelationClass::Linked => "Observed association",
        CorrelationClass::Uncertain => "Unresolved association",
        _ => "Resolution unavailable",
    };
    let nodes = split(
        if width < 1000.0 { 0.0 } else { width },
        evidence_node(
            "Files",
            frame.file_coverage.label(),
            "file",
            &outcome.file_observation_ids,
        ),
        evidence_node(
            "Network",
            frame.network_coverage.label(),
            "network",
            &outcome.network_observation_ids,
        ),
        0.5,
    );
    let color = if outcome.class == CorrelationClass::Uncertain {
        STATUS_WARN
    } else {
        MINT
    };
    panel()
        .key("watch-correlation")
        .child(title("Evidence correlation"))
        .child(badge(classification, color, "#203542").self_start())
        .child(note(outcome.reason.label()))
        .child(nodes)
        .child(note(format!(
            "Epoch {} · Through {} · Arrival #{}",
            frame.epoch,
            stamp(outcome.metadata.cutoff.event_time_ms),
            outcome.metadata.cutoff.arrival_id
        )))
}

pub(super) fn recheck(value: &CorrelationRecheck) -> El {
    panel()
        .child(title("Evidence recheck"))
        .child(note(
            value
                .metadata
                .verification_reason
                .as_deref()
                .unwrap_or("Result unavailable"),
        ))
        .child(note(format!(
            "{} original records available · {} expired · Checked {}",
            value.metadata.coverage.considered,
            value.metadata.coverage.expired,
            stamp(value.checked_at_ms)
        )))
}

fn evidence_node(heading: &str, coverage: &str, key: &str, ids: &[u64]) -> El {
    let mut node = stack()
        .padding(10.0)
        .border(1.0, hex(CARD_EDGE))
        .radius(8.0)
        .child(label(heading, TEXT_PRIMARY))
        .child(note(coverage));
    if ids.is_empty() {
        node = node.child(note("No observation references in this interval."));
    }
    for id in ids {
        node = node.child(
            observation_link(
                &format!("watch-correlation-{key}-{id}"),
                &format!("Open observation #{id}"),
                *id,
            )
            .self_start(),
        );
    }
    node
}
