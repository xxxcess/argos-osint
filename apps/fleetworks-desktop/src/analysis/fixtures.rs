//! Bounded synthetic replies for the production native views and input tests.

use fleetworks_contracts::analysis::AnalysisCoverage;
use fleetworks_contracts::analysis::AnalysisExploration;
use fleetworks_contracts::analysis::AnalysisRow;
use fleetworks_contracts::analysis::AnalysisRun;
use fleetworks_contracts::analysis::AnalysisScope;
use fleetworks_contracts::analysis::ChartData;
use fleetworks_contracts::analysis::ChartKind;
use fleetworks_contracts::analysis::ChartMark;
use fleetworks_contracts::analysis::CoverageMethod;
use fleetworks_contracts::analysis::CsvDelimiter;
use fleetworks_contracts::analysis::DatasetKey;
use fleetworks_contracts::analysis::DatasetProduct;
use fleetworks_contracts::analysis::DatasetProfile;
use fleetworks_contracts::analysis::DatasetRef;
use fleetworks_contracts::analysis::ExplorationCandidate;
use fleetworks_contracts::analysis::ExplorationContext;
use fleetworks_contracts::analysis::ExplorationFieldRoles;
use fleetworks_contracts::analysis::ExplorationRoadmap;
use fleetworks_contracts::analysis::FieldRelationship;
use fleetworks_contracts::analysis::FieldRelationshipSupport;
use fleetworks_contracts::analysis::Finding;
use fleetworks_contracts::analysis::FindingData;
use fleetworks_contracts::analysis::GraphEdge;
use fleetworks_contracts::analysis::GraphEdgeKind;
use fleetworks_contracts::analysis::GraphNode;
use fleetworks_contracts::analysis::Lens;
use fleetworks_contracts::analysis::ProductBuildCoverage;
use fleetworks_contracts::analysis::ProductStatus;
use fleetworks_contracts::analysis::PublishedProduct;
use fleetworks_contracts::analysis::RunMode;
use fleetworks_contracts::analysis::RunStatus;
use fleetworks_contracts::analysis::Stage;
use fleetworks_contracts::analysis::StageReceipt;
use fleetworks_contracts::analysis::StageStatus;
use fleetworks_contracts::analysis::Verification;
use fleetworks_contracts::analysis::VerificationReceipt;
use fleetworks_contracts::analysis::ANALYSIS_EXPLORATION_FEATURE;
use fleetworks_contracts::analysis::ANALYSIS_EXPLORATION_LENS_CHOICE_FEATURE;
use fleetworks_contracts::analysis::ANALYSIS_EXPLORATION_NEXT_FEATURE;
use fleetworks_contracts::analysis::ANALYSIS_EXPLORATION_ROADMAP_FEATURE;
use fleetworks_contracts::analysis::CHANGE_COMPARISON_COLUMNS;
use fleetworks_contracts::analysis::CHANGE_COMPARISON_TOTALS;
use fleetworks_contracts::analysis::DATASET_ANALYSIS_FEATURE;
use fleetworks_contracts::context::Permission;
use fleetworks_contracts::resource_admission::JobResources;
use fleetworks_contracts::resource_admission::ResourceVector;
use fleetworks_contracts::resource_admission::ResourceWait;

use crate::analysis::exploration::Exploration;
use crate::analysis::exploration::ExplorationPanel;
use crate::analysis::exploration::Phase;
use crate::analysis::exploration::ProductFamily;
use crate::analysis::exploration::EVIDENCE_KEY;
use crate::analysis::DataPage;
use crate::analysis::ProductModal;
use crate::analysis::ProductView;
use crate::analysis::JOB_OPERATION;
use crate::app::Load;
use crate::app::Page;
use crate::app::State;
use crate::backend::ActivityJob;
use crate::backend::JobDetail;

mod weather;

fn dataset(
    key: DatasetKey,
    title: &str,
    revision: &str,
    fields: &[&str],
    count: u64,
) -> DatasetRef {
    let mut profile = DatasetRef::new(
        key,
        title.to_owned(),
        revision.to_owned(),
        fields.iter().map(|field| (*field).to_owned()).collect(),
    );
    profile.row_count = Some(count);
    profile
}

fn table(columns: &[&str], rows: &[&[&str]]) -> FindingData {
    FindingData::Table {
        columns: columns.iter().map(|value| (*value).to_owned()).collect(),
        rows: rows
            .iter()
            .map(|row| row.iter().map(|value| (*value).to_owned()).collect())
            .collect(),
    }
}

fn change_table(rows: &[&[&str]]) -> FindingData {
    let columns: Vec<_> = CHANGE_COMPARISON_COLUMNS
        .into_iter()
        .chain(CHANGE_COMPARISON_TOTALS)
        .collect();
    table(&columns, rows)
}

fn finding(lens: Lens) -> Finding {
    let (title, detail, method, status, data) = match lens {
        Lens::Spectrum => ("Transit time profile", "Transit time is present in 11 of 12 records.", "Exact column counts", Verification::Verified,
            table(&["Field", "Present", "Missing"], &[&["Transit days", "11", "1"], &["Region", "12", "0"]])),
        Lens::Sentinel => ("One missing transit time", "Record CSV-7 has no transit time. Its other source values are present.", "Missing-value audit", Verification::Verified,
            table(&["Source row", "Field", "State"], &[&["csv-7", "Transit days", "Missing"]])),
        Lens::Resolve => ("Similar order records", "Two rows share the same region and product. Review the IDs before using them as a match.", "Attribute overlap", Verification::Inferred,
            table(&["First row", "Second row", "Shared attributes"], &[&["csv-7", "csv-9", "Region, Product"]])),
        Lens::Nexus => ("Orders by warehouse", "Connections represent a shared warehouse field in the source rows.", "Shared-attribute relationships", Verification::Observed,
            FindingData::Graph {
                nodes: [("csv-7", "Order 7"), ("csv-9", "Order 9"), ("west", "West depot")].into_iter()
                    .map(|(id, label)| GraphNode::new(id.to_owned(), label.to_owned())).collect(),
                edges: [("csv-7", "west"), ("csv-9", "west")].into_iter()
                    .map(|(from, to)| GraphEdge::new(from.to_owned(), to.to_owned(), GraphEdgeKind::SharedAttribute)).collect(),
            }),
        Lens::Ensemble => ("Orders by region", "Seven orders are in West and five are in East.", "Exact group counts", Verification::Verified,
            table(&["Region", "Orders"], &[&["West", "7"], &["East", "5"]])),
        Lens::Pulse => ("Changes across shipment dates", "The three observed dates contain three, four, and five orders.", "Grouped temporal observations", Verification::Verified,
            table(&["Date", "Orders"], &[&["2026-11-12", "3"], &["2026-11-13", "4"], &["2026-11-14", "5"]])),
        _ => ("Delay prediction prerequisites", "Only two labeled delays are available. The sample cannot support a held-out estimate.", "Target eligibility check", Verification::Unsupported,
            table(&["Outcome", "Labeled rows"], &[&["Late", "2"], &["On time", "10"]])),
    };
    let mut result = Finding::new(
        title.to_owned(),
        detail.to_owned(),
        method.to_owned(),
        status,
    );
    result.stage = super::lens_stage(lens);
    result.lens = Some(lens);
    result.denominator = Some(12);
    result.evidence = vec!["csv-7".to_owned()];
    result.data = Some(data);
    if lens == Lens::Oracle {
        result
            .limitations
            .push("A larger labeled revision is needed before evaluating a model.".to_owned());
    }
    result
}

fn job(run: &AnalysisRun, status: &str) -> ActivityJob {
    let failed = status == "failed";
    ActivityJob {
        id: run.job_id.clone(),
        app: "analysis".to_owned(),
        title: "Warehouse orders analysis".to_owned(),
        operation: JOB_OPERATION.to_owned(),
        state: status.to_owned(),
        phase: if failed { "Vet" } else { "Analyze" }.to_owned(),
        active_since: "2026-11-14T10:25:00Z".to_owned(),
        finished_at: if failed { "2026-11-14T10:25:12Z" } else { "" }.to_owned(),
        progress_done: Some(if failed { 2 } else { 4 }),
        progress_total: Some(7),
        error_summary: if failed {
            "The source revision is no longer available."
        } else {
            ""
        }
        .to_owned(),
        private_details_available: true,
        activity_actions_available: false,
        status_only: false,
        can_cancel: false,
        can_retry: false,
        can_stop: false,
        stop_pauses: false,
        can_resume: false,
        can_delete: false,
        action_reason_code: String::new(),
    }
}

fn resource_wait_job(run: &AnalysisRun) -> ActivityJob {
    let mut job = job(run, "queued");
    job.phase = ResourceWait::Memory.phase().to_owned();
    job.active_since.clear();
    job.progress_done = None;
    job.progress_total = None;
    job
}

fn delivery_fixture() -> DatasetRef {
    dataset(
        DatasetKey::Csv {
            id: "delivery-fixture".to_owned(),
        },
        "delivery_events.csv",
        "delivery-20260907",
        &[
            "event_time",
            "carrier",
            "region",
            "shipment_id",
            "delivery_minutes",
            "final_status",
        ],
        48_000,
    )
}

fn text_review_findings() -> Vec<Finding> {
    let mut structured = finding(Lens::Resolve);
    structured.lens = Some(Lens::EntityLinkReview);
    structured.stage = Stage::Analyze;
    let mut clues = Finding::new(
        "Similar text for review".to_owned(),
        "Compared 10 distinct snippets in incident_note across the 36-row analysis window."
            .to_owned(),
        "Text token Jaccard v1".to_owned(),
        Verification::Inferred,
    )
    .with_stage(Stage::Publish);
    clues.lens = Some(Lens::EntityLinkReview);
    clues.evidence = ["csv-7", "csv-9", "csv-12", "csv-16"]
        .map(str::to_owned)
        .to_vec();
    clues
        .limitations
        .push("Open both source rows to check IDs, amounts, dates and context.".to_owned());
    let pairs = [(&clues.evidence[0..2], 0.82), (&clues.evidence[2..4], 0.64)];
    let marks = pairs
        .iter()
        .enumerate()
        .filter_map(|(index, (rows, score))| {
            let mut mark = ChartMark::numeric(format!("Pair {}", index + 1), *score)?;
            mark.table_row = Some(index);
            mark.evidence = rows.to_vec();
            Some(mark)
        })
        .collect();
    clues.chart = Some(ChartData::new(ChartKind::Dots, "Word overlap", marks));
    clues.data = Some(table(
        &["First row", "Second row", "Word overlap"],
        &[&["csv-7", "csv-9", "0.82"], &["csv-12", "csv-16", "0.64"]],
    ));
    vec![structured, clues]
}

fn spectrum_projection_findings() -> Vec<Finding> {
    let mut summary = Finding::new(
        "Numeric summary".to_owned(),
        "Counts and means use every numeric cell in the selected fields.".to_owned(),
        "Full-source finite numeric reductions v1".to_owned(),
        Verification::Observed,
    );
    summary.data = Some(table(
        &["Field", "Numeric rows", "Mean"],
        &[
            &["intake_minutes", "5000", "12.6"],
            &["transit_minutes", "4950", "50.3"],
        ],
    ));
    let mut projection = Finding::new(
        "First principal component".to_owned(),
        "Two measures share 95.1% of standardized variance across 4,950 complete rows out of 5,000 scanned.".to_owned(),
        "Bounded complete-case correlation PCA v2".to_owned(),
        Verification::Estimated,
    );
    projection.denominator = Some(4_950);
    projection.evidence = ["csv-7", "csv-9"].map(str::to_owned).to_vec();
    projection.data = Some(table(
        &["Input field", "Axis weight"],
        &[&["intake_minutes", "0.707"], &["transit_minutes", "0.707"]],
    ));
    vec![summary, projection]
}

fn profile_fixture(source: &DatasetRef, running: bool) -> DatasetProfile {
    let mut profile = DatasetProfile::new(
        "fixture-dataset-profile".to_owned(),
        source.row_count,
        &source.fields,
    );
    profile.status = if running {
        RunStatus::Running
    } else {
        RunStatus::Completed
    };
    profile.rows_profiled = if running {
        2_400
    } else {
        source.row_count.unwrap_or_default()
    };
    if source.title != "delivery_events.csv" {
        return profile;
    }
    for column in &mut profile.columns {
        match column.name.as_str() {
            "event_time" => {
                column.temporal = profile.rows_profiled;
                column.distinct_at_least = if running { 5 } else { 84 };
            }
            "carrier" | "region" => column.distinct_at_least = 4,
            "shipment_id" => column.distinct_at_least = 256,
            "delivery_minutes" => {
                column.numeric = profile.rows_profiled;
                column.distinct_at_least = 83;
            }
            "final_status" => column.distinct_at_least = 2,
            _ => {}
        }
    }
    let (trend, comparison, quality) = if running {
        (
            ProductStatus::Checking,
            ProductStatus::Checking,
            ProductStatus::Checking,
        )
    } else {
        (
            ProductStatus::Recommended,
            ProductStatus::Available,
            ProductStatus::Available,
        )
    };
    let mut pulse = DatasetProduct::new(
        Lens::Pulse,
        trend,
        if running {
            "Measuring time coverage"
        } else {
            "12 weeks of dated records"
        }
        .to_owned(),
    );
    pulse.order_field = Some("event_time".to_owned());
    pulse.group_field = Some("region".to_owned());
    pulse.measure_field = Some("delivery_minutes".to_owned());
    let mut ensemble = DatasetProduct::new(
        Lens::Ensemble,
        comparison,
        if running {
            "Counting records by carrier"
        } else {
            "4 carriers with usable records"
        }
        .to_owned(),
    );
    ensemble.title = "Carrier comparison".to_owned();
    ensemble.group_field = Some("carrier".to_owned());
    ensemble.measure_field = Some("delivery_minutes".to_owned());
    profile.products = vec![
        pulse,
        ensemble,
        DatasetProduct::new(
            Lens::Spectrum,
            quality,
            if running {
                "Reading column values"
            } else {
                "Column profiles ready"
            }
            .to_owned(),
        ),
        DatasetProduct::new(
            Lens::Sentinel,
            quality,
            if running {
                "Checking column quality"
            } else {
                "Column checks complete"
            }
            .to_owned(),
        ),
    ];
    let mut change = DatasetProduct::new(
        Lens::ChangeInvestigation,
        comparison,
        "Dates, carriers, and delivery minutes support a change investigation".to_owned(),
    );
    change.order_field = Some("event_time".to_owned());
    change.group_field = Some("carrier".to_owned());
    change.measure_field = Some("delivery_minutes".to_owned());
    profile.products.push(change);
    if !running {
        let fits_model = profile.rows_profiled <= 4_096;
        let mut oracle = DatasetProduct::new(
            Lens::Oracle,
            if fits_model {
                ProductStatus::NeedsInput
            } else {
                ProductStatus::Unsupported
            },
            if fits_model {
                "Confirm the outcome field to evaluate predictions."
            } else {
                "Model evaluation requires a revision within 4,096 rows and 16 MiB."
            }
            .to_owned(),
        );
        oracle.title = "Delay risk assessment".to_owned();
        profile.products.push(oracle);
        if fits_model {
            let mut model = DatasetProduct::new(
                Lens::ModelReadiness,
                ProductStatus::NeedsInput,
                "Confirm the target and review the dated holdout".to_owned(),
            );
            model.order_field = Some("event_time".to_owned());
            profile.products.push(model);
        }
    }
    profile
}

fn delivery_finding(verification: Verification) -> Finding {
    let mut result = Finding::new(
        "Delivery times rose in the North region".to_owned(),
        "Average delivery time rose from 54 to 72 minutes in one week.".to_owned(),
        "Full-revision temporal aggregation".to_owned(),
        verification,
    );
    result.stage = Stage::Analyze;
    result.lens = Some(Lens::Pulse);
    result.denominator = Some(48_000);
    result.evidence = vec!["csv-7".to_owned(), "csv-9".to_owned()];
    result.data = Some(table(
        &["Week starting", "Records", "Average delivery"],
        &[
            &["2026-08-17", "488", "54 min"],
            &["2026-08-24", "515", "72 min"],
        ],
    ));
    let marks = [
        ("2026-08-17", 54, 488, "csv-7"),
        ("2026-08-24", 72, 515, "csv-9"),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, (week, minutes, count, row))| {
        let mut mark = ChartMark::new(week, minutes.into());
        mark.position = Some(index as i64);
        mark.count = Some(count);
        mark.table_row = Some(index);
        mark.evidence.push(row.to_owned());
        mark
    })
    .collect();
    let mut chart = ChartData::new(ChartKind::Line, "minutes", marks);
    chart.x_label = Some("Week starting".to_owned());
    result.chart = Some(chart);
    result
}

fn change_finding() -> Finding {
    let mut finding = Finding::new(
        "Mean delivery time rose 18 minutes".to_owned(),
        "Boreal contributed 15 minutes. Both carriers made up half of each week's eligible records.".to_owned(),
        "Matched UTC weeks and group contributions".to_owned(),
        Verification::Observed,
    )
    .with_stage(Stage::Analyze);
    finding.denominator = Some(960);
    finding.data = Some(change_table(&[
        &[
            "Overall", "54", "72", "480", "480", "18", "0", "18", "25920", "34560",
        ],
        &[
            "Atlas", "50", "56", "240", "240", "3", "0", "3", "12000", "13440",
        ],
        &[
            "Boreal", "58", "88", "240", "240", "15", "0", "15", "13920", "21120",
        ],
    ]));
    finding.evidence.push("csv-7".to_owned());
    let marks = [
        ("Overall", 54, 72, 960),
        ("Atlas", 50, 56, 480),
        ("Boreal", 58, 88, 480),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, (label, earlier, later, count))| {
        let mut mark = ChartMark::new(label, later.into());
        mark.comparison = Some(earlier.into());
        mark.count = Some(count);
        mark.table_row = Some(index);
        mark
    })
    .collect();
    let mut chart = ChartData::new(ChartKind::Paired, "minutes", marks);
    chart.comparison_labels = Some(["Aug 17".to_owned(), "Aug 24".to_owned()]);
    finding.chart = Some(chart);
    finding
}

/// Synthetic responses shaped like the outputs of the corresponding CSV regressions.
fn supplier_distribution(field: &str, groups: &[(&str, u64)]) -> Finding {
    let mut finding = Finding::new(
        format!("Distribution of {field}"),
        "8 populated values in the source window.".into(),
        "Exact window distribution v1".into(),
        Verification::Observed,
    )
    .with_stage(Stage::Extract);
    finding.denominator = Some(8);
    let marks = groups
        .iter()
        .map(|&(label, count)| {
            let mut mark = ChartMark::new(label, count.into());
            mark.count = Some(count);
            mark.denominator = finding.denominator;
            mark
        })
        .collect();
    finding.chart = Some(ChartData::new(ChartKind::Bars, "Records", marks));
    finding
}

struct StudioCase {
    source: DatasetRef,
    profile: DatasetProfile,
    lens: Lens,
    findings: Vec<Finding>,
    reason: &'static str,
}

fn studio_case(scene: &str) -> Option<StudioCase> {
    let (name, fields, count, lens, reason) = match scene {
        "studio-delivery" | "studio-explore" | "studio-focus" | "studio-compact-evidence"
        | "studio-long-text" => (
            "delivery_events.csv",
            &["event_time", "carrier", "region", "shipment_id", "delivery_minutes"][..],
            48_000,
            Lens::ChangeInvestigation,
            "A date, region, and duration support a weekly comparison.",
        ),
        "studio-combined-fields" => (
            "delivery_checks.csv",
            &["address_ok", "route_ok", "on_time", "reviewed"][..],
            8,
            Lens::Spectrum,
            "Compare the recorded outcomes of three delivery checks.",
        ),
        "studio-suppliers" => (
            "suppliers.csv",
            &["id", "name", "address", "tax_id", "contact_domain"][..],
            8,
            Lens::EntityLinkReview,
            "Repeated addresses and domains provide candidate links to review.",
        ),
        "studio-churn" => (
            "churn.csv",
            &["customer_id", "snapshot_date", "tenure_months", "plan_type", "region", "cancellation_date", "churn_next_30d"][..],
            1_200,
            Lens::ModelReadiness,
            "A labeled outcome and prediction date support a check for features that arrive too late.",
        ),
        _ => return None,
    };
    let mut source = dataset(
        DatasetKey::Csv {
            id: scene.to_owned(),
        },
        name,
        "fixture-03",
        fields,
        count,
    );
    let mut findings = match lens {
        Lens::Spectrum => vec![
            supplier_distribution("address_ok", &[("Yes", 6), ("No", 2)]),
            supplier_distribution("route_ok", &[("Yes", 6), ("No", 2)]),
            supplier_distribution("on_time", &[("No", 5), ("Yes", 3)]),
            supplier_distribution("reviewed", &[("Pending", 6), ("Complete", 2)]),
        ],
        Lens::ChangeInvestigation => {
            let mut overall = Finding::new(
                "North deliveries took 18 minutes longer".into(),
                "The North mean rose from 54 to 72 minutes. Other regions changed by at most two minutes.".into(),
                "Weekly mean across 6,000 deliveries in each period.".into(),
                Verification::Observed,
            ).with_stage(Stage::Analyze);
            let mut chart = ChartData::new(
                ChartKind::Paired,
                "minutes",
                [
                    ("North", 54, 72),
                    ("South", 52, 54),
                    ("East", 48, 47),
                    ("West", 56, 56),
                ]
                .into_iter()
                .enumerate()
                .map(|(index, (region, first, second))| {
                    let mut mark = ChartMark::new(region, second.into());
                    mark.comparison = Some(first.into());
                    mark.count = Some(12_000);
                    mark.table_row = Some(index);
                    mark
                })
                .collect(),
            );
            chart.comparison_labels = Some(["Aug 17".to_owned(), "Aug 24".to_owned()]);
            chart.x_label = Some("region".to_owned());
            overall.chart = Some(chart);
            overall.denominator = Some(48_000);
            overall.data = Some(change_table(&[
                &[
                    "North", "54", "72", "6000", "6000", "4.5", "0", "4.5", "324000", "432000",
                ],
                &[
                    "South", "52", "54", "6000", "6000", "0.5", "0", "0.5", "312000", "324000",
                ],
                &[
                    "East", "48", "47", "6000", "6000", "-0.25", "0", "-0.25", "288000", "282000",
                ],
                &[
                    "West", "56", "56", "6000", "6000", "0", "0", "0", "336000", "336000",
                ],
            ]));
            overall
                .limitations
                .push("Duration alone cannot explain the increase.".into());
            let mut carriers = Finding::new(
                "Change in mean delivery minutes within North".into(),
                "Carrier B rose from 58 to 84 minutes and contributed 13 of the 18 extra minutes. Each carrier handled half of the region’s deliveries.".into(),
                "Matched weekly means weighted by carrier volume".into(),
                Verification::Observed,
            ).with_stage(Stage::Analyze);
            let mut chart = ChartData::new(
                ChartKind::Paired,
                "minutes",
                [("Carrier A", 50, 60), ("Carrier B", 58, 84)]
                    .into_iter()
                    .enumerate()
                    .map(|(index, (carrier, before, after))| {
                        let mut mark = ChartMark::new(carrier, after.into());
                        mark.comparison = Some(before.into());
                        mark.count = Some(6_000);
                        mark.table_row = Some(index);
                        mark
                    })
                    .collect(),
            );
            chart.comparison_labels = Some(["Aug 17".to_owned(), "Aug 24".to_owned()]);
            chart.x_label = Some("carrier".to_owned());
            carriers.chart = Some(chart);
            carriers.denominator = Some(12_000);
            carriers.data = Some(change_table(&[
                &[
                    "Carrier A",
                    "50",
                    "60",
                    "3000",
                    "3000",
                    "5",
                    "0",
                    "5",
                    "150000",
                    "180000",
                ],
                &[
                    "Carrier B",
                    "58",
                    "84",
                    "3000",
                    "3000",
                    "13",
                    "0",
                    "13",
                    "174000",
                    "252000",
                ],
            ]));
            vec![overall, carriers]
        }
        Lens::EntityLinkReview => {
            let mut graph = Finding::new(
                "Check the link between suppliers 501 and 502".into(),
                "501 and 502 share an address and a contact domain. Their tax IDs conflict.".into(),
                "Check matching attributes against both original records.".into(),
                Verification::Inferred,
            )
            .with_stage(Stage::Analyze);
            graph.denominator = Some(8);
            graph.data = Some(FindingData::Graph {
                nodes: vec![
                    GraphNode::new("s01".to_owned(), "501 · North Pier Supply".to_owned()),
                    GraphNode::new("s02".to_owned(), "502 · North Pier Ltd".to_owned()),
                    GraphNode::new("address".to_owned(), "18 Bay St".to_owned()),
                    GraphNode::new("domain".to_owned(), "pier.example".to_owned()),
                ],
                edges: vec![
                    GraphEdge::new(
                        "s01".to_owned(),
                        "address".to_owned(),
                        GraphEdgeKind::SharedAttribute,
                    ),
                    GraphEdge::new(
                        "s02".to_owned(),
                        "address".to_owned(),
                        GraphEdgeKind::SharedAttribute,
                    ),
                    GraphEdge::new(
                        "s01".to_owned(),
                        "domain".to_owned(),
                        GraphEdgeKind::SharedAttribute,
                    ),
                    GraphEdge::new(
                        "s02".to_owned(),
                        "domain".to_owned(),
                        GraphEdgeKind::SharedAttribute,
                    ),
                ],
            });
            graph.limitations.push(
                "Confirm the tax IDs with a trusted register before merging the records.".into(),
            );
            let mut comparison = Finding::new(
                "Highest-ranked candidate".into(),
                "The conflicting IDs keep the candidate unresolved.".into(),
                "Attribute comparison".into(),
                Verification::Inferred,
            )
            .with_stage(Stage::Analyze);
            comparison.data = Some(table(
                &["Field", "First record", "Second record", "Review"],
                &[
                    &["address", "18 Bay St", "18 Bay St", "Shared value"],
                    &[
                        "contact_domain",
                        "pier.example",
                        "pier.example",
                        "Shared value",
                    ],
                    &["tax_id", "T-101", "T-208", "Different values"],
                ],
            ));
            vec![
                graph,
                comparison,
                supplier_distribution(
                    "address",
                    &[
                        ("18 Bay St", 3),
                        ("1 Market Pl", 1),
                        ("10 Hill Rd", 1),
                        ("2 Hill Rd", 1),
                        ("7 Oak St", 1),
                        ("7 Oak Street", 1),
                    ],
                ),
                supplier_distribution(
                    "contact_domain",
                    &[
                        ("atlas.example", 2),
                        ("pier.example", 2),
                        ("cedar.example", 1),
                        ("jetty.example", 1),
                        ("river.example", 1),
                        ("south.example", 1),
                    ],
                ),
            ]
        }
        Lens::ModelReadiness => {
            let mut cutoff = Finding::new(
                "Cancellation date reveals the outcome".into(),
                "Cancellation date is populated for 240 of 240 customers who churned and 0 of 960 who stayed. All 240 dates follow the September 1 cutoff.".into(),
                "Compare each populated timestamp with its prediction cutoff.".into(),
                Verification::Observed,
            ).with_stage(Stage::Analyze);
            cutoff.denominator = Some(1_200);
            cutoff.chart = Some(ChartData::new(
                ChartKind::Bars,
                "Values recorded after cutoff",
                vec![
                    ChartMark::new("Cancellation date", 240.into()),
                    ChartMark::new("Plan type", 0.into()),
                    ChartMark::new("Tenure", 0.into()),
                    ChartMark::new("Region", 0.into()),
                ],
            ));
            cutoff
                .limitations
                .push("Exclude cancellation date and repeat verification before training.".into());
            vec![cutoff]
        }
        _ => return None,
    };
    if scene == "studio-long-text" {
        source.title = format!(
            "{}.csv",
            "QuarterlyDeliveryPerformanceReconciliation".repeat(3)
        );
        findings[0].title = "WarehousesReportingDeliveryTurnaroundByCarrier".repeat(3);
        findings[1].chart.as_mut().unwrap().x_label =
            Some("CarrierOperationalIdentifier".repeat(3));
    }
    for (index, finding) in findings.iter_mut().enumerate() {
        finding.lens = Some(lens);
        finding.id = Some(format!("{scene}-{index}"));
    }
    Some(StudioCase {
        profile: profile_fixture(&source, false),
        source,
        lens,
        findings,
        reason,
    })
}

impl State {
    fn seed_exploration_fixture(&mut self, scene: &str) -> bool {
        self.seed_exploration_case(scene, studio_case(scene))
    }

    fn seed_exploration_case(&mut self, scene: &str, studio: Option<StudioCase>) -> bool {
        if scene == "history" {
            if !self.seed_exploration_fixture("publish") {
                return false;
            }
            let Some(mut next) = self
                .analysis
                .exploration
                .as_ref()
                .and_then(|e| e.snapshot.clone())
            else {
                return false;
            };
            next.context.previous_job_id = Some(next.run.job_id.clone());
            next.context.eligible_lenses = vec![Lens::Spectrum, Lens::Sentinel, Lens::Ensemble];
            next.context.selection_reason =
                "Review how many values are present in each field.".into();
            next.run.job_id = "fixture-spectrum".into();
            next.run.lens = Lens::Spectrum;
            let mut result = Finding::new(
                "Coverage across fields".into(),
                "All 48,000 rows include a value in both fields.".into(),
                "Full-revision field counts".into(),
                Verification::Verified,
            )
            .with_stage(Stage::Analyze);
            result.id = Some("fixture-spectrum-coverage".into());
            result.lens = Some(Lens::Spectrum);
            result.denominator = Some(48_000);
            result.data = Some(table(
                &["Field", "Present", "Missing"],
                &[&["carrier", "48000", "0"], &["region", "48000", "0"]],
            ));
            next.run.findings = vec![result];
            next.publication = Some(PublishedProduct::new(
                Lens::Spectrum,
                next.run.job_id.clone(),
            ));
            return self.fixture_accept_guided_snapshot(next);
        }
        let intelligence = matches!(scene, "intelligence-roadmap" | "field-relationships");
        let numeric = matches!(scene, "numeric" | "field-relationships");
        let through = match scene {
            "studio-products" if studio.is_some() => Stage::Publish,
            "entry" | "ready" | "initialize" | "numeric" => Stage::Ingest,
            "explore" | "reconnecting" => Stage::Analyze,
            "verify" => Stage::Verify,
            "publish"
            | "no-finding"
            | "studio-delivery"
            | "studio-combined-fields"
            | "studio-suppliers"
            | "studio-churn"
            | "studio-explore"
            | "studio-focus"
            | "studio-long-text"
            | "intelligence-roadmap"
            | "field-relationships"
            | "studio-compact-evidence" => Stage::Publish,
            _ => return false,
        };
        let capabilities = self
            .connection
            .capabilities
            .get_or_insert_with(Default::default);
        for feature in [
            ANALYSIS_EXPLORATION_FEATURE,
            ANALYSIS_EXPLORATION_LENS_CHOICE_FEATURE,
            ANALYSIS_EXPLORATION_NEXT_FEATURE,
        ] {
            if !capabilities.features.iter().any(|known| known == feature) {
                capabilities.features.push(feature.to_owned());
            }
        }
        if intelligence {
            capabilities
                .features
                .push(ANALYSIS_EXPLORATION_ROADMAP_FEATURE.to_owned());
        }
        if !capabilities
            .permissions
            .contains(&Permission::ReadWorkstationActivity)
        {
            capabilities
                .permissions
                .push(Permission::ReadWorkstationActivity);
        }

        let source = if numeric {
            dataset(
                DatasetKey::Csv {
                    id: "numeric-fixture".to_owned(),
                },
                "sample_01.csv",
                "sample-01",
                &["Field A", "Field B", "Field C", "Field D"],
                1000,
            )
        } else {
            studio
                .as_ref()
                .map_or_else(delivery_fixture, |case| case.source.clone())
        };
        let lens = studio.as_ref().map_or(
            if scene == "field-relationships" {
                Lens::Spectrum
            } else {
                Lens::Pulse
            },
            |case| case.lens,
        );
        let mut profile = studio.as_ref().map_or_else(
            || profile_fixture(&source, false),
            |case| case.profile.clone(),
        );
        if numeric {
            profile.columns[0].numeric = 1000;
            profile.columns[1].missing = 200;
            profile.columns[1].numeric = 800;
            profile.columns[2].distinct_at_least = 4;
            profile.columns[3].temporal = 1000;
        }
        let scope = AnalysisScope::new(source.key.clone(), source.revision.clone());
        self.page = Page::Brain;
        self.analysis.data = Some(DataPage::Profile);
        self.analysis.datasets = Load::Ready(vec![source.clone()]);
        self.analysis.use_profile(source.clone());
        self.analysis.workspace = Load::Ready(profile.clone());
        // Capture the expanded list in this scene. The profile scene starts collapsed.
        self.analysis.other_products_expanded = scene == "entry";
        let mut exploration = Exploration::new(scope.clone(), source.title.clone());
        exploration.checked = true;
        exploration.open = scene != "entry";

        if !matches!(scene, "entry" | "ready") {
            let mut run = AnalysisRun::new(
                "fixture-exploration".to_owned(),
                scope,
                lens,
                RunMode::Continue,
            );
            run.status = if through == Stage::Publish {
                RunStatus::Completed
            } else {
                RunStatus::Running
            };
            for stage in Stage::ALL {
                let status = if stage < through || run.status == RunStatus::Completed {
                    StageStatus::Complete
                } else if stage == through {
                    StageStatus::Running
                } else {
                    StageStatus::Pending
                };
                let mut receipt = StageReceipt::new(stage, status);
                if scene == "no-finding" && stage == Stage::Publish {
                    receipt.status = StageStatus::Skipped;
                    receipt.detail = Some("No finding met the support requirements.".to_owned());
                }
                if status == StageStatus::Complete {
                    receipt.rows_read = profile.rows_profiled;
                    receipt.rows_total = Some(profile.rows_profiled);
                    if studio.is_some() {
                        let method = if lens == Lens::ChangeInvestigation {
                            CoverageMethod::FullScan
                        } else {
                            CoverageMethod::Window
                        };
                        receipt.coverage = Some(AnalysisCoverage::new(
                            method,
                            profile.rows_profiled,
                            profile.total_rows,
                        ));
                    }
                }
                if scene == "explore" && stage == Stage::Analyze {
                    receipt.rows_read = 3_072;
                    receipt.rows_total = Some(profile.rows_profiled);
                    receipt.coverage = Some(AnalysisCoverage::new(
                        CoverageMethod::Sample,
                        3_072,
                        Some(profile.rows_profiled),
                    ));
                }
                if scene == "verify" && stage == Stage::Verify {
                    receipt.rows_read = profile.rows_profiled / 2;
                    receipt.rows_total = Some(profile.rows_profiled);
                }
                if intelligence && stage == Stage::Verify {
                    receipt.verification = Some(VerificationReceipt::Passed {
                        cited_rows: if numeric { 0 } else { 2 },
                    });
                }
                run.receipts.push(receipt);
            }
            let reason = if let Some(case) = studio {
                run.findings = case.findings;
                case.reason
            } else {
                if through >= Stage::Verify && !numeric && scene != "no-finding" {
                    // The live Verify scene has not yet completed its source rescan.
                    let verification = if through == Stage::Verify {
                        Verification::Observed
                    } else {
                        Verification::Verified
                    };
                    run.findings.push(delivery_finding(verification));
                }
                "Dated delivery events support a comparison across weeks."
            };
            let mut context = ExplorationContext::new(
                source.title,
                profile.job_id,
                profile.columns,
                profile.rows_profiled,
                if scene == "studio-products" {
                    vec![
                        lens,
                        Lens::Spectrum,
                        Lens::Sentinel,
                        Lens::Nexus,
                        Lens::Pulse,
                    ]
                } else if scene == "publish" {
                    vec![lens, Lens::Spectrum, Lens::Sentinel, Lens::Ensemble]
                } else if lens == Lens::Spectrum {
                    vec![lens, Lens::Sentinel]
                } else {
                    vec![lens, Lens::Spectrum]
                },
                reason.to_owned(),
            );
            if scene == "explore" {
                use fleetworks_contracts::analysis::{
                    SelectionCounts, SelectionFunnel, SelectionProducer, SelectionReceipt,
                    SelectionStage,
                };
                // Synthetic provenance for the native execution disclosure only.
                let mut receipt = SelectionReceipt::new(SelectionProducer::NeuralPolicy);
                receipt.model_stage = Some(SelectionStage::Selected);
                receipt.model_funnel = Some(SelectionFunnel::new(
                    SelectionCounts {
                        configurations: 12,
                        plans: 8,
                        observations: 6,
                        score_calls: 1,
                        scores: 6,
                        above_threshold: 3,
                    },
                    256,
                    "fixture-v1".to_owned(),
                ));
                context.selection_receipt = Some(receipt);
            }
            if numeric {
                use fleetworks_contracts::analysis::{FieldHistogram, PairGrid};
                exploration.studio.profile_field = 1;
                context.selection_reason =
                    "Two numeric fields and an ordered field were recorded.".to_owned();
                let edges: Vec<_> = (0..=8).map(|i| (i * 10).to_string()).collect();
                let counts = vec![
                    12, 6, 2, 0, 0, 0, 0, 0, 20, 22, 12, 6, 0, 0, 0, 0, 18, 36, 44, 18, 4, 0, 0, 0,
                    0, 20, 46, 64, 42, 10, 2, 0, 0, 0, 18, 36, 56, 36, 12, 2, 0, 0, 0, 12, 28, 52,
                    36, 12, 0, 0, 0, 0, 4, 16, 40, 20, 0, 0, 0, 0, 0, 4, 12, 20,
                ];
                context.histograms = vec![
                    FieldHistogram {
                        field: 0,
                        edges: edges.clone(),
                        counts: (0..8)
                            .map(|x| 25 + counts.iter().skip(x).step_by(8).sum::<u64>())
                            .collect(),
                    },
                    FieldHistogram {
                        field: 1,
                        edges,
                        counts: counts.chunks_exact(8).map(|row| row.iter().sum()).collect(),
                    },
                ];
                context.scatter = vec![PairGrid { x: 0, y: 1, counts }];
            }
            if intelligence {
                let options = |lens, reason: &str| ExplorationCandidate {
                    lens,
                    roles: ExplorationFieldRoles::default(),
                    reason: reason.to_owned(),
                    coverage: ProductBuildCoverage::new(
                        context.rows_profiled,
                        true,
                        context.rows_profiled,
                        context.rows_profiled,
                    ),
                    lens_cost: 1,
                };
                context.roadmap = Some(ExplorationRoadmap {
                    selected: options(lens, &context.selection_reason),
                    alternatives: context
                        .eligible_lenses
                        .iter()
                        .copied()
                        .skip(1)
                        .map(|lens| {
                            options(
                                lens,
                                "The completed profile supports an additional independent check.",
                            )
                        })
                        .collect(),
                    remaining_lenses: 2,
                    previous_verification: None,
                    relationships: context
                        .scatter
                        .iter()
                        .map(|grid| FieldRelationship {
                            fields: [grid.x, grid.y],
                            support: FieldRelationshipSupport::NumericAssociation {
                                binned_pearson_milli: 843,
                            },
                            jointly_usable_rows: grid.counts.iter().sum(),
                            examined_rows: context.rows_profiled,
                            source_rows: context.rows_profiled,
                            evidence: None,
                        })
                        .collect(),
                });
            }
            let mut snapshot = AnalysisExploration::new(run, context);
            if scene == "publish" || intelligence || scene.starts_with("studio-") {
                snapshot.publication =
                    Some(PublishedProduct::new(lens, snapshot.run.job_id.clone()));
            }
            exploration.snapshot = Some(Box::new(snapshot));
            if scene == "reconnecting" {
                exploration.read_error = Some("The companion is unavailable.".to_owned());
            }
        }
        match scene {
            "intelligence-roadmap" => {
                exploration.studio.intelligence_panel = Some(ExplorationPanel::Roadmap)
            }
            "field-relationships" => {
                exploration.studio.intelligence_panel = Some(ExplorationPanel::Relationships)
            }
            "studio-explore" | "studio-long-text" => {
                exploration.review_phase = Some(Phase::Explore)
            }
            "studio-focus" => exploration.studio.focus = true,
            "studio-combined-fields" => {
                exploration.studio.discovery.collapsed = true;
                exploration.studio.combine_fields = true;
            }
            "studio-compact-evidence" => {
                exploration.studio.discovery.collapsed = true;
                exploration.studio.selected_mark = Some(0);
                exploration.studio.evidence_opener = Some(EVIDENCE_KEY.to_owned());
            }
            _ => {}
        }
        self.workspace_destination = Some(crate::workspace_navigation::WorkspaceRoute::Studio);
        self.analysis.exploration = Some(exploration);
        true
    }

    fn prepare_analysis_fixture(&mut self) {
        self.backend_kind = fleetworks_workstation::native::BackendKind::Local;
        let capabilities = self
            .connection
            .capabilities
            .get_or_insert_with(Default::default);
        if !capabilities
            .features
            .iter()
            .any(|feature| feature == DATASET_ANALYSIS_FEATURE)
        {
            capabilities
                .features
                .push(DATASET_ANALYSIS_FEATURE.to_owned());
        }

        for permission in [
            fleetworks_contracts::context::Permission::SubmitInteractive,
            fleetworks_contracts::context::Permission::MaintainBackend,
            fleetworks_contracts::context::Permission::CancelJob,
            fleetworks_contracts::context::Permission::StopJob,
        ] {
            if !capabilities.permissions.contains(&permission) {
                capabilities.permissions.push(permission);
            }
        }
    }

    /// Install one synthetic analysis reply in the normal App, Data or Job view.
    pub fn seed_analysis_fixture(&mut self, scene: &str) -> bool {
        if !self.fixture {
            return false;
        }
        let (scene, reviewed_finding) = match scene {
            "product-text-review-selected" => ("product-text-review", Some(1)),
            "product-spectrum-projection-selected" => ("product-spectrum-projection", Some(1)),
            _ => (scene, None),
        };
        self.prepare_analysis_fixture();

        if let Some(name) = scene.strip_prefix("guided-") {
            if !self.seed_exploration_fixture(name) {
                return false;
            }
            if let Some(e) = &mut self.analysis.exploration {
                e.review_phase = Some(if name == "studio-delivery" {
                    Phase::Explore
                } else {
                    Phase::Verify
                });
            }
            return true;
        }
        let product = match scene {
            "studio-atlas" => Some((ProductFamily::Atlas, "studio-suppliers")),
            "studio-pulse" => Some((ProductFamily::Pulse, "studio-delivery")),
            "studio-frontier" => Some((ProductFamily::Frontier, "studio-delivery")),
            "studio-synthesis" => Some((ProductFamily::Synthesis, "studio-delivery")),
            _ => None,
        };
        if let Some((family, base)) = product {
            if !self.seed_exploration_fixture(base) {
                return false;
            }
            let Some(e) = &mut self.analysis.exploration else {
                return false;
            };
            let Some(s) = &mut e.snapshot else {
                return false;
            };
            e.studio.discovery.collapsed = true;
            e.studio.product_family = Some(family);
            if family == ProductFamily::Atlas {
                // The fixture records shared fields only, without an identity match.
                let graph = &mut s.run.findings[0];
                graph.verification = Verification::Observed;
                graph.title = "Shared supplier attributes".into();
                graph.limitations = vec!["These shared fields do not establish identity.".into()];
            } else {
                s.context
                    .eligible_lenses
                    .extend([Lens::Sentinel, Lens::Nexus, Lens::Pulse]);
            }
            return true;
        }
        if scene.starts_with("studio-") {
            return self.seed_exploration_fixture(scene);
        }
        if let Some(exploration_scene) = scene.strip_prefix("exploration-") {
            return self.seed_exploration_fixture(exploration_scene);
        }

        let csv = dataset(
            DatasetKey::Csv {
                id: "fixture-csv".to_owned(),
            },
            "Warehouse orders",
            "warehouse-20261114",
            &[
                "Order",
                "Region",
                "Product",
                "Ship date",
                "Transit days",
                "Late",
            ],
            12,
        );
        let actors = dataset(
            DatasetKey::Actors,
            "Actors",
            "actors-fixture",
            &["Actor", "Category", "Region"],
            3,
        );
        let bbk = dataset(
            DatasetKey::Bbk { session_id: None },
            "BBK games",
            "bbk-games-fixture",
            &["Game", "Ruleset", "Turns"],
            6,
        );
        let bbk_session = dataset(
            DatasetKey::Bbk {
                session_id: Some("bbk-fixture".to_owned()),
            },
            "Game 2026-12-05 10:30",
            "bbk-fixture-public",
            &["Game", "Turn", "Ruleset"],
            6,
        );
        self.analysis.datasets = Load::Ready(vec![actors.clone(), bbk, csv.clone(), bbk_session]);
        match scene {
            "data-collections" | "data-filtered" => {
                self.advertise_watch_fixture();
                self.page = Page::Brain;
                self.analysis.data = None;
                if let Load::Ready(datasets) = &mut self.analysis.datasets {
                    let mut delivery = delivery_fixture();
                    delivery.title = "Delivery events".to_owned();
                    datasets.extend([
                        dataset(
                            DatasetKey::Csv {
                                id: "fixture-notes".into(),
                            },
                            "Incident notes",
                            "notes-fixture",
                            &["Incident", "Site"],
                            240,
                        ),
                        delivery,
                    ]);
                }
                self.fixture_filter_datasets(if scene == "data-filtered" {
                    "warehouse"
                } else {
                    ""
                });
                return true;
            }
            "import" | "inbox-import-recovery" => {
                let source = delivery_fixture();
                self.page = Page::Brain;
                self.analysis.data = Some(DataPage::Import);
                self.analysis.datasets = Load::Ready(Vec::new());
                self.analysis.csv.path = Some(source.title.into());
                self.analysis.csv.delimiter = CsvDelimiter::Auto;
                self.analysis.csv.headers = Load::Ready(source.fields);
                if scene == "inbox-import-recovery" {
                    self.analysis.data = None;
                    self.analysis.csv.headers =
                        Load::Failed(super::import_preview::INVALID_ENCODING.to_owned());
                    self.record_analysis_import_issue();
                    self.page = Page::Workstation;
                    self.observe_inbox_snapshot();
                    self.open_inbox();
                }
                return true;
            }
            "actors-profile" => {
                self.page = Page::Brain;
                self.analysis.data = Some(DataPage::Profile);
                self.analysis.use_profile(actors.clone());
                self.analysis.workspace = Load::Ready(profile_fixture(&actors, false));
                return true;
            }
            "profiling" | "profile" | "profile-model" | "build-confirmation" | "build-edited"
            | "build-invalid" | "build-submitting" | "build-waiting" | "build-running"
            | "build-failed" | "build-ready" => {
                let mut source = delivery_fixture();
                if scene == "profile-model" {
                    source.row_count = Some(1_200);
                }
                self.analysis.datasets = Load::Ready(vec![source.clone()]);
                self.page = Page::Brain;
                self.analysis.data = Some(DataPage::Profile);
                self.analysis.use_profile(source.clone());
                self.analysis.workspace =
                    Load::Ready(profile_fixture(&source, scene == "profiling"));
                if scene != "profiling" && scene != "profile-model" {
                    self.seed_product_build_fixture(scene);
                }
                return true;
            }
            "apps" => {
                self.advertise_watch_fixture();
                self.page = Page::Workstation;
                return true;
            }
            _ => {}
        }

        let blocked = scene == "stage-blocked";
        let published = matches!(
            scene,
            "published"
                | "published-option"
                | "product-modal"
                | "product-evidence"
                | "product-graph"
                | "product-change"
                | "product-text-review"
                | "product-spectrum-projection"
        );
        let lens = match scene {
            "sentinel" => Lens::Sentinel,
            "resolve" => Lens::Resolve,
            "nexus" | "product-graph" => Lens::Nexus,
            "product-change" => Lens::ChangeInvestigation,
            "product-text-review" => Lens::EntityLinkReview,
            "product-spectrum-projection" => Lens::Spectrum,
            "ensemble" => Lens::Ensemble,
            "pulse" | "stage-blocked" | "published" | "published-option" | "product-modal"
            | "product-evidence" => Lens::Pulse,
            "oracle" => Lens::Oracle,
            "spectrum"
            | "laboratory"
            | "inline-evidence"
            | "jobs-running"
            | "jobs-failed"
            | "jobs-resource-wait"
            | "workstation-status"
            | "workstation-resource-wait"
            | "assistant-off" => Lens::Spectrum,
            _ => return false,
        };
        let source = if scene == "product-text-review" {
            dataset(
                DatasetKey::Csv {
                    id: "dock-incidents-fixture".to_owned(),
                },
                "dock_incidents.csv",
                "dock-incidents-20261114",
                &["incident_id", "location", "incident_note"],
                36,
            )
        } else if scene == "product-spectrum-projection" {
            dataset(
                DatasetKey::Csv {
                    id: "transit-fixture".to_owned(),
                },
                "transit_times.csv",
                "transit-20261114",
                &[
                    "shipment_id",
                    "pickup_date",
                    "intake_minutes",
                    "transit_minutes",
                ],
                5_000,
            )
        } else if blocked {
            actors
        } else if published && scene != "product-graph" {
            delivery_fixture()
        } else {
            csv
        };
        self.analysis.use_profile(source.clone());
        self.analysis.workspace = Load::Ready(profile_fixture(&source, false));
        if let Some(scope) = &mut self.analysis.scope {
            if matches!(scene, "product-text-review" | "product-spectrum-projection") {
                scope.fields.clone_from(&source.fields);
            } else if published && scene != "product-graph" {
                scope.group_field = Some(
                    if lens == Lens::ChangeInvestigation {
                        "carrier"
                    } else {
                        "region"
                    }
                    .to_owned(),
                );
                scope.order_field = Some("event_time".to_owned());
                scope.target_field = Some("delivery_minutes".to_owned());
            } else if !blocked {
                scope.group_field = Some("Region".to_owned());
                scope.order_field = Some("Ship date".to_owned());
                scope.target_field = Some("Late".to_owned());
            }
        }

        let Some(scope) = self.analysis.scope.clone() else {
            return false;
        };
        let waiting = matches!(scene, "jobs-resource-wait" | "workstation-resource-wait");
        let full =
            waiting || matches!(scene, "jobs-running" | "jobs-failed" | "workstation-status");
        let mode = if full {
            RunMode::Full
        } else if published {
            RunMode::Continue
        } else {
            RunMode::Stage(super::lens_stage(lens))
        };
        let mut run = AnalysisRun::new("analysis-fixture-job".to_owned(), scope, lens, mode);
        run.status = match scene {
            "jobs-running" | "workstation-status" => RunStatus::Running,
            "jobs-failed" => RunStatus::Failed,
            "jobs-resource-wait" | "workstation-resource-wait" => RunStatus::Queued,
            _ => RunStatus::Completed,
        };
        for stage in Stage::ALL {
            let status = if waiting {
                StageStatus::Pending
            } else if blocked && stage >= Stage::Analyze {
                StageStatus::Skipped
            } else if run.status == RunStatus::Running && stage == Stage::Analyze {
                StageStatus::Running
            } else if run.status == RunStatus::Failed && stage == Stage::Vet {
                StageStatus::Failed
            } else if (run.status == RunStatus::Running && stage > Stage::Analyze)
                || (run.status == RunStatus::Failed && stage > Stage::Vet)
                || (!full && !published && stage > super::lens_stage(lens))
            {
                StageStatus::Pending
            } else {
                StageStatus::Complete
            };
            let mut receipt = StageReceipt::new(stage, status);
            if status == StageStatus::Complete {
                receipt.rows_read = source.row_count.unwrap_or_default();
                receipt.rows_total = Some(receipt.rows_read);
            }
            if status == StageStatus::Running {
                receipt.rows_read = 7;
                receipt.rows_total = Some(12);
            }
            receipt.detail = match status {
                StageStatus::Failed => Some("The pinned revision could not be read. Select the dataset again before retrying.".to_owned()),
                StageStatus::Skipped => Some("No ordered observations are present in this Actor dataset.".to_owned()),
                _ => None,
            };
            run.receipts.push(receipt);
        }
        if published {
            run.findings = match scene {
                "product-graph" => vec![finding(lens)],
                "product-change" => vec![change_finding()],
                "product-text-review" => text_review_findings(),
                "product-spectrum-projection" => spectrum_projection_findings(),
                _ => vec![delivery_finding(Verification::Verified)],
            };
            if let Load::Ready(profile) = &mut self.analysis.workspace {
                profile
                    .published
                    .push(PublishedProduct::new(lens, run.job_id.clone()));
            }
        } else if full && run.status == RunStatus::Completed {
            run.findings = Lens::ALL.into_iter().map(finding).collect();
        } else if !blocked && !waiting {
            run.findings = vec![finding(lens)];
        }
        self.analysis.set_run(run.clone());
        if matches!(scene, "inline-evidence" | "nexus" | "published") {
            self.analysis.expanded.insert(0);
        }
        if scene == "published" {
            self.reveal_control("analysis-findings");
        }
        if scene == "inline-evidence" {
            self.analysis.evidence.insert(
                "csv-7".to_owned(),
                Load::Ready(AnalysisRow::new(
                    "csv-7".to_owned(),
                    [
                        Some("Order 7"),
                        Some("West"),
                        Some("Fasteners"),
                        Some("2026-11-14"),
                        None,
                        Some("yes"),
                    ]
                    .into_iter()
                    .map(|value| value.map(str::to_owned))
                    .collect(),
                )),
            );
            self.reveal_control("analysis-finding-0-details");
        }
        if scene == "assistant-off" {
            let settings = fleetworks_contracts::chat::QaSettings::new(
                false,
                fleetworks_contracts::chat::QaPhase::Off,
                1,
                1,
                false,
            );
            self.seed_inbox_qa_fixture(settings, None);
        }
        match scene {
            "laboratory" => {
                self.page = Page::Brain;
                self.analysis.data = Some(DataPage::Profile);
                self.analysis.show_all_products = true;
            }
            "jobs-running" | "jobs-failed" | "jobs-resource-wait" => {
                self.page = Page::Jobs;
                let job = match scene {
                    "jobs-running" => job(&run, "running"),
                    "jobs-failed" => job(&run, "failed"),
                    _ => resource_wait_job(&run),
                };
                self.backend.selected_job = Some(job.id.clone());
                self.backend.detail = Load::Ready(JobDetail {
                    job,
                    stages: Vec::new(),
                    private_details_available: true,
                    activity_actions_available: false,
                    resources: if waiting {
                        Load::Ready(Some(JobResources {
                            requested: ResourceVector {
                                cpu_millicores: 350,
                                memory_bytes: 96 * 1024 * 1024,
                                disk_bytes: 80 * 1024 * 1024,
                            },
                            granted: None,
                            waiting: Some(ResourceWait::Memory),
                            generation: 2,
                            draining: false,
                        }))
                    } else {
                        Load::Idle
                    },
                    maintenance_result: None,
                });
            }
            "workstation-status" | "workstation-resource-wait" => {
                self.advertise_watch_fixture();
                self.page = Page::Workstation;
                let job = if waiting {
                    resource_wait_job(&run)
                } else {
                    job(&run, "running")
                };
                self.fixture_workstation_active_jobs(vec![job]);
            }
            "published-option"
            | "product-modal"
            | "product-evidence"
            | "product-graph"
            | "product-change"
            | "product-text-review"
            | "product-spectrum-projection" => {
                self.page = Page::Brain;
                self.analysis.data = Some(DataPage::Profile);
                if scene != "published-option" {
                    self.analysis.expanded.insert(0);
                    let evidence = scene == "product-evidence";
                    self.analysis.product_inline = scene == "product-change";
                    self.analysis.product_modal = Some(ProductModal {
                        title: DatasetProduct::new(lens, ProductStatus::Available, String::new())
                            .title,
                        job_id: run.job_id.clone(),
                        scope: Some(run.scope.clone()),
                        exact_scope: false,
                        lens: Some(lens),
                        opener: format!("analysis-product-{}-open", lens.id()),
                        run: Load::Ready(run),
                        view: if evidence {
                            ProductView::Evidence
                        } else {
                            ProductView::Overview
                        },
                        finding: evidence.then_some(0).or(reviewed_finding),
                        mark: evidence.then_some(1),
                        table: false,
                        compare_finding: None,
                        from_inbox: false,
                        require_publication: true,
                    });
                }
            }
            _ => {
                self.page = Page::Brain;
                self.analysis.data = Some(DataPage::Lens(lens));
            }
        }
        true
    }
}
