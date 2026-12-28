//! Reduce authorized Studio responses to content-free activity. Reading a saved
//! result does not imply the analysis is running again.

mod decision;

use std::collections::VecDeque;

use fleetworks_contracts::analysis::AnalysisRun;
use fleetworks_contracts::analysis::DatasetProfile;
use fleetworks_contracts::analysis::Lens;
use fleetworks_contracts::analysis::RunStatus;
use fleetworks_contracts::analysis::Stage;
use fleetworks_contracts::analysis::StageReceipt;
use fleetworks_contracts::analysis::StageStatus;
use fleetworks_contracts::analysis::VerificationReceipt;

use crate::app::Load;
use crate::cloud::Cloud;
use crate::cloud::Signal;
use crate::cloud::Source;

pub(super) fn profile(
    previous: &Load<DatasetProfile>,
    profile: &DatasetProfile,
) -> Option<(Signal, &'static str)> {
    match previous {
        Load::Ready(old)
            if old.job_id == profile.job_id
                && old.status == profile.status
                && old.rows_profiled == profile.rows_profiled =>
        {
            return None
        }
        Load::Ready(old) if old.job_id == profile.job_id => {}
        _ if !matches!(profile.status, RunStatus::Queued | RunStatus::Running) => return None,
        _ => {}
    }
    match profile.status {
        RunStatus::Queued => Some((Signal::Waiting, "Profile queued")),
        RunStatus::Running => Some((Signal::Aggregate, "Profiling rows")),
        RunStatus::Completed => Some((Signal::Aggregate, "Profile complete")),
        RunStatus::Cancelled => Some((Signal::Warning, "Profile cancelled")),
        RunStatus::Failed => Some((Signal::Critical, "Profile failed")),
        _ => None,
    }
}

// Product builds, the laboratory and guided exploration can observe the same
// job. Keep one cursor per recent job, dropped with AnalysisState on rebind.
#[derive(Default)]
pub(super) struct Progress {
    jobs: VecDeque<Cursor>,
    recommended: VecDeque<String>,
}

#[derive(Default)]
struct Cursor {
    id: String,
    status: Option<RunStatus>,
    stages: [Option<Reading>; Stage::ALL.len()],
    findings: usize,
    selection_pending: bool,
    selection_shown: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Reading {
    status: StageStatus,
    rows: u64,
    verification: Option<VerificationReceipt>,
}

impl Progress {
    pub(super) fn observe(
        &mut self,
        run: &AnalysisRun,
        submitted: bool,
        cloud: &mut Cloud,
        clock: f64,
    ) {
        self.changes(run, submitted, |kind, label, count| {
            cloud.record(Source::Studio, kind, label, count, clock);
        });
    }

    fn changes(
        &mut self,
        run: &AnalysisRun,
        submitted: bool,
        mut emit: impl FnMut(Signal, &'static str, u64),
    ) {
        let index = match self.jobs.iter().position(|job| job.id == run.job_id) {
            Some(index) => index,
            None if !submitted && !super::active(run) => return,
            None => {
                if self.jobs.len() >= 64 {
                    self.jobs.pop_front();
                }
                self.jobs.push_back(Cursor {
                    id: run.job_id.clone(),
                    ..Cursor::default()
                });
                self.jobs.len() - 1
            }
        };
        let job = &mut self.jobs[index];
        match job.status {
            Some(RunStatus::Completed | RunStatus::Cancelled | RunStatus::Failed) => return,
            Some(RunStatus::Running) if run.status == RunStatus::Queued => return,
            _ => {}
        }
        let changed = job.status.replace(run.status) != Some(run.status);
        if changed && run.status == RunStatus::Queued {
            emit(Signal::Waiting, "Analysis queued", 0);
        }
        let mut activity = false;
        let mut failed = false;
        for receipt in &run.receipts {
            let Some(slot) = Stage::ALL.iter().position(|stage| *stage == receipt.stage) else {
                continue;
            };
            let Some((signal, label)) = stage_signal(receipt, run.lens) else {
                continue;
            };
            let current = Reading {
                status: receipt.status,
                rows: receipt.rows_read,
                verification: receipt.verification,
            };
            if let Some(old) = job.stages[slot] {
                if old == current
                    || old.status != StageStatus::Running
                    || (current.status == StageStatus::Running && current.rows < old.rows)
                {
                    continue;
                }
            }
            job.stages[slot] = Some(current);
            failed |= current.status == StageStatus::Failed;
            emit(signal, label, current.rows);
            activity = true;
        }
        if run.findings.len() > job.findings {
            let added = run.findings.len() - job.findings;
            job.findings = run.findings.len();
            emit(Signal::Finding, "New findings", added as u64);
        }
        if changed {
            match run.status {
                RunStatus::Running if !activity => emit(Signal::Process, "Analysis running", 0),
                RunStatus::Failed if !failed => emit(Signal::Critical, "Analysis failed", 0),
                RunStatus::Cancelled => emit(Signal::Warning, "Analysis cancelled", 0),
                RunStatus::Completed => emit(Signal::Process, "Analysis complete", 0),
                _ => {}
            }
        }
    }
}

fn stage_signal(receipt: &StageReceipt, lens: Lens) -> Option<(Signal, &'static str)> {
    match receipt.status {
        StageStatus::Running | StageStatus::Complete => {}
        StageStatus::Failed => return Some((Signal::Critical, receipt.stage.label())),
        _ => return None,
    }
    match receipt.stage {
        Stage::Ingest => Some((Signal::Transfer, "Ingest rows")),
        Stage::Extract => Some((Signal::Transfer, "Extract fields")),
        Stage::Vet => Some((Signal::Process, "Check values")),
        Stage::Organize => Some((Signal::Aggregate, "Organize rows")),
        Stage::Analyze => Some((Signal::Process, lens.label())),
        Stage::Verify => match receipt.verification {
            Some(VerificationReceipt::Passed { .. }) => Some((Signal::Verified, "Checks passed")),
            Some(VerificationReceipt::Failed) => Some((Signal::Warning, "Checks failed")),
            _ => Some((Signal::Process, "Verification stage")),
        },
        Stage::Publish => Some((Signal::Transfer, "Publication stage")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fleetworks_contracts::analysis::AnalysisScope;
    use fleetworks_contracts::analysis::DatasetKey;
    use fleetworks_contracts::analysis::Finding;
    use fleetworks_contracts::analysis::RunMode;
    use fleetworks_contracts::analysis::Verification;

    #[test]
    fn studio_traces_only_new_receipts_and_counts_across_observers() {
        let mut progress = Progress::default();
        let mut run = AnalysisRun::new(
            "job".into(),
            AnalysisScope::new(DatasetKey::Actors, "revision".into()),
            Lens::Spectrum,
            RunMode::Full,
        );
        let mut events = Vec::new();
        let mut collect = |_: Signal, label: &'static str, units: u64| events.push((label, units));
        run.status = RunStatus::Completed;
        progress.changes(&run, false, &mut collect);
        run.status = RunStatus::Running;
        let mut receipt = StageReceipt::new(Stage::Organize, StageStatus::Running);
        receipt.rows_read = 400;
        run.receipts.push(receipt);
        progress.changes(&run, false, &mut collect);
        progress.changes(&run, false, &mut collect);
        run.receipts[0].rows_read = 350;
        progress.changes(&run, false, &mut collect);
        run.receipts[0].rows_read = 500;
        run.receipts[0].status = StageStatus::Complete;
        run.receipts
            .push(StageReceipt::new(Stage::Verify, StageStatus::Complete));
        run.findings.push(Finding::new(
            "private".into(),
            String::new(),
            String::new(),
            Verification::Observed,
        ));
        run.status = RunStatus::Completed;
        progress.changes(&run, false, &mut collect);
        progress.changes(&run, true, &mut collect);
        assert_eq!(
            events,
            [
                ("Organize rows", 400),
                ("Organize rows", 500),
                ("Verification stage", 0),
                ("New findings", 1),
                ("Analysis complete", 0)
            ]
        );
    }

    #[test]
    fn studio_verified_requires_a_positive_receipt() {
        let mut receipt = StageReceipt::new(Stage::Verify, StageStatus::Complete);
        assert!(matches!(
            stage_signal(&receipt, Lens::Spectrum),
            Some((Signal::Process, _))
        ));
        receipt.verification = Some(VerificationReceipt::Failed);
        assert!(matches!(
            stage_signal(&receipt, Lens::Spectrum),
            Some((Signal::Warning, _))
        ));
        receipt.verification = Some(VerificationReceipt::Passed { cited_rows: 10 });
        assert!(matches!(
            stage_signal(&receipt, Lens::Spectrum),
            Some((Signal::Verified, _))
        ));
    }

    #[test]
    fn studio_profile_ignores_saved_results_and_unchanged_polls() {
        let mut next = DatasetProfile::new("job".into(), None, &[]);
        next.status = RunStatus::Completed;
        assert!(profile(&Load::Idle, &next).is_none());
        next.status = RunStatus::Running;
        let previous = Load::Ready(next.clone());
        assert!(profile(&previous, &next).is_none());
        next.rows_profiled = 99;
        assert!(matches!(
            profile(&previous, &next),
            Some((Signal::Aggregate, _))
        ));
    }
}
