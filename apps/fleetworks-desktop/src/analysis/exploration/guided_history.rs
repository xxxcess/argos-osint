//! Bounded predecessor history for one pinned, guided exploration journey.

use fleetworks_contracts::analysis::AnalysisExploration;
use fleetworks_contracts::analysis::AnalysisRequest;
use fleetworks_contracts::analysis::AnalysisResponse;
use rune::Tx;

use crate::app::State;
use crate::connection::RequestTask;

use super::stage_findings;
use super::Exploration;
use super::Phase;
use super::StudioLesson;
use super::StudioView;

// A guided journey can admit at most three lenses, including the current one.
const MAX_PREDECESSORS: usize = 2;
const SCROLL_KEY: &str = "analysis-exploration-scroll";
const RETURN_KEY: &str = "analysis-guided-current-lens";
const HISTORY_KEY: &str = "analysis-guided-previous-results";

#[derive(Default)]
struct Position {
    phase: Option<Phase>,
    step: usize,
    finding_id: Option<String>,
    studio: StudioView,
    details: bool,
    evidence_path: bool,
    scroll_y: f32,
}

struct PreviousResult {
    snapshot: Box<AnalysisExploration>,
    position: Position,
}

#[derive(Default)]
pub(super) struct GuidedHistory {
    previous: Vec<PreviousResult>,
    selected: Option<String>,
    live_position: Option<Position>,
    requested: Option<String>,
    request: Option<RequestTask>,
    error: Option<String>,
}

impl Exploration {
    /// The viewed result can differ from the current run that polling and mutations own.
    pub(crate) fn displayed_snapshot(&self) -> Option<&AnalysisExploration> {
        self.guided
            .selected
            .as_deref()
            .and_then(|selected| {
                self.guided
                    .previous
                    .iter()
                    .find(|entry| entry.snapshot.run.job_id == selected)
                    .map(|entry| entry.snapshot.as_ref())
            })
            .or(self.snapshot.as_deref())
    }

    pub(crate) fn viewing_guided_history(&self) -> bool {
        self.guided.selected.is_some()
    }

    pub(crate) fn guided_history(&self) -> impl Iterator<Item = &AnalysisExploration> {
        self.guided
            .previous
            .iter()
            .filter(|_| self.bookmark_live.is_none())
            .map(|entry| entry.snapshot.as_ref())
    }

    pub(crate) fn guided_history_loading(&self) -> bool {
        self.guided.requested.is_some()
    }

    pub(crate) fn guided_history_error(&self) -> Option<&str> {
        self.guided.error.as_deref()
    }

    fn guided_position(&self, snapshot: &AnalysisExploration) -> Position {
        let phase = self
            .review_phase
            .unwrap_or_else(|| Phase::current(&snapshot.run));
        let finding_id = stage_findings(snapshot, phase)
            .get(self.review_step)
            .and_then(|(_, finding)| finding.id.clone());
        Position {
            phase: self.review_phase,
            step: self.review_step,
            finding_id,
            studio: self.studio.clone(),
            details: self.details,
            evidence_path: self.evidence_path,
            scroll_y: self.scroll_y.get(),
        }
    }

    fn restore_guided_position(&mut self, mut position: Position, tx: &mut Tx) {
        if let Some(snapshot) = self.displayed_snapshot() {
            let latest = Phase::current(&snapshot.run);
            position.phase = position.phase.filter(|phase| *phase <= latest);
            let findings = stage_findings(snapshot, position.phase.unwrap_or(latest));
            if let Some(id) = position.finding_id.as_deref() {
                if let Some(step) = findings
                    .iter()
                    .position(|(_, finding)| finding.id.as_deref() == Some(id))
                {
                    position.step = step;
                } else {
                    position.step = 0;
                    position.studio.reset_finding();
                }
            } else {
                position.step = position.step.min(findings.len().saturating_sub(1));
            }
        }
        position.studio.findings_query.focused = false;
        self.review_phase = position.phase;
        self.review_step = position.step;
        self.studio = position.studio;
        self.details = position.details;
        self.evidence_path = position.evidence_path;
        self.entry_offset = (0.0, 0.0);
        self.restore_scroll_y = None;
        self.scroll_y.set(position.scroll_y);
        tx.scroll_to_y(SCROLL_KEY, position.scroll_y);
    }

    pub(super) fn remember_guided_predecessor(&mut self, successor: &AnalysisExploration) {
        self.guided.request = None;
        self.guided.requested = None;
        self.guided.error = None;
        let Some(current) = self.snapshot.as_deref() else {
            return;
        };
        if successor.context.previous_job_id.as_deref() != Some(current.run.job_id.as_str())
            || successor.context.profile_job_id != current.context.profile_job_id
            || !current.can_advance()
        {
            // A separate exploration of the same revision starts a new chain.
            self.guided = GuidedHistory::default();
            self.show_guided_history = false;
            return;
        }

        let mut position = if let Some(position) = self.guided.live_position.take() {
            position
        } else {
            self.guided_position(current)
        };
        // The saved predecessor opens its evidence, not the admission slide.
        if position.studio.lesson == StudioLesson::NextLens {
            position.studio.lesson = StudioLesson::Result;
        }
        let current = self
            .snapshot
            .take()
            .expect("the current predecessor was checked");
        self.guided
            .previous
            .retain(|entry| entry.snapshot.run.job_id != current.run.job_id);
        self.guided.previous.insert(
            0,
            PreviousResult {
                snapshot: current,
                position,
            },
        );
        self.guided.previous.truncate(MAX_PREDECESSORS);
        self.guided.live_position = self.viewing_guided_history().then(Position::default);
    }

    fn missing_guided_predecessor(&self) -> Option<&str> {
        if self.bookmark_live.is_some()
            || self.restoring_bookmark.is_some()
            || self.guided.previous.len() >= MAX_PREDECESSORS
        {
            return None;
        }
        let current = self.snapshot.as_deref()?;
        let tail = self
            .guided
            .previous
            .last()
            .map_or(current, |entry| entry.snapshot.as_ref());
        let id = tail.context.previous_job_id.as_deref()?;
        (id != current.run.job_id
            && !self
                .guided
                .previous
                .iter()
                .any(|entry| entry.snapshot.run.job_id == id))
        .then_some(id)
    }

    fn add_guided_predecessor(&mut self, snapshot: Box<AnalysisExploration>) -> bool {
        let Some(current) = self.snapshot.as_deref() else {
            return false;
        };
        if self.missing_guided_predecessor() != Some(snapshot.run.job_id.as_str())
            || snapshot.run.scope.dataset != self.scope.dataset
            || snapshot.run.scope.revision != self.scope.revision
            || snapshot.context.profile_job_id != current.context.profile_job_id
            || !snapshot.can_advance()
        {
            return false;
        }
        self.guided.previous.push(PreviousResult {
            snapshot,
            position: Position::default(),
        });
        true
    }

    fn select_guided_predecessor(&mut self, job_id: &str, tx: &mut Tx) -> bool {
        if !self.open
            || self.bookmark_live.is_some()
            || self.restoring_bookmark.is_some()
            || self.changing()
            || self.retrying_start()
        {
            return false;
        }
        let Some(next) = self
            .guided
            .previous
            .iter()
            .position(|entry| entry.snapshot.run.job_id == job_id)
        else {
            return false;
        };
        let Some(displayed) = self.displayed_snapshot() else {
            return false;
        };
        let position = self.guided_position(displayed);
        if let Some(active) = self.guided.selected.as_deref() {
            if let Some(previous) = self
                .guided
                .previous
                .iter_mut()
                .find(|entry| entry.snapshot.run.job_id == active)
            {
                previous.position = position;
            }
        } else {
            self.guided.live_position = Some(position);
        }

        let position = std::mem::take(&mut self.guided.previous[next].position);
        self.guided.selected = Some(job_id.to_owned());
        self.show_guided_history = false;
        self.restore_guided_position(position, tx);
        tx.focus(RETURN_KEY, tx.focus_visible());
        true
    }

    pub(super) fn return_from_guided_history(&mut self, tx: &mut Tx) -> bool {
        if !self.viewing_guided_history() {
            return false;
        }
        if let Some(displayed) = self.displayed_snapshot() {
            let position = self.guided_position(displayed);
            let id = displayed.run.job_id.clone();
            if let Some(previous) = self
                .guided
                .previous
                .iter_mut()
                .find(|entry| entry.snapshot.run.job_id == id)
            {
                previous.position = position;
            }
        }
        self.guided.selected = None;
        let position = self.guided.live_position.take().unwrap_or_default();
        self.restore_guided_position(position, tx);
        tx.focus(HISTORY_KEY, tx.focus_visible());
        true
    }
}

impl State {
    pub(crate) fn open_guided_history_job(&mut self, job_id: &str, tx: &mut Tx) {
        if self.analysis_exploration_supported()
            && self
                .analysis
                .exploration
                .as_mut()
                .is_some_and(|exploration| exploration.select_guided_predecessor(job_id, tx))
        {
            self.refresh_active_studio_review();
        }
    }

    /// Recover saved predecessors from exact authorized reads after reopening a journey.
    pub(crate) fn refresh_guided_history(&mut self) {
        if !self.analysis_exploration_supported() {
            return;
        }
        let Some(exploration) = self
            .analysis
            .exploration
            .as_mut()
            .filter(|exploration| exploration.open && !exploration.guided_history_loading())
        else {
            return;
        };
        let Some(job_id) = exploration.missing_guided_predecessor().map(str::to_owned) else {
            return;
        };
        exploration.guided.requested = Some(job_id.clone());
        exploration.guided.error = None;
        let generation = self.analysis.exploration_generation;
        let authority = self.origin_revision();
        let request = self.analysis_request(
            AnalysisRequest::ExplorationJob {
                job_id: job_id.clone(),
            },
            move |state, result| {
                if state.analysis.exploration_generation != generation
                    || state.origin_revision() != authority
                {
                    return;
                }
                let allowed = state.analysis_exploration_supported();
                let Some(exploration) = state.analysis.exploration.as_mut() else {
                    return;
                };
                if exploration.guided.requested.as_deref() != Some(job_id.as_str()) {
                    return;
                }
                exploration.guided.requested = None;
                exploration.guided.request = None;
                if !allowed {
                    return;
                }
                if let Ok(AnalysisResponse::Exploration(Some(snapshot))) = result {
                    if exploration.add_guided_predecessor(snapshot) {
                        state.refresh_guided_history();
                        return;
                    }
                }
                exploration.guided.error =
                    Some("This previous lens result is unavailable.".to_owned());
            },
        );
        if let Some(exploration) = &mut self.analysis.exploration {
            exploration.guided.request = request;
            if exploration.guided.request.is_none() {
                exploration.guided.requested = None;
                if !self.fixture {
                    exploration.guided.error =
                        Some("The companion could not load previous results.".to_owned());
                }
            }
        }
    }
}

#[cfg(test)]
impl State {
    pub(crate) fn fixture_supply_guided_predecessor(
        &mut self,
        snapshot: Box<AnalysisExploration>,
    ) -> bool {
        self.analysis
            .exploration
            .as_mut()
            .is_some_and(|exploration| exploration.add_guided_predecessor(snapshot))
    }
}

#[cfg(test)]
mod tests {
    use fleetworks_contracts::analysis::Lens;
    use fleetworks_contracts::analysis::PublishedProduct;
    use fleetworks_contracts::analysis::RunStatus;
    use fleetworks_contracts::analysis::Stage;
    use fleetworks_contracts::analysis::StageStatus;

    use super::super::Operation;
    use super::AnalysisResponse;
    use super::Phase;
    use super::Tx;

    #[test]
    fn manual_start_stays_at_intake_through_a_completed_update() {
        for manual in [true, false] {
            let mut state = crate::tests::registered_fixture();
            assert!(state.seed_analysis_fixture("exploration-publish"));
            if manual {
                state.start_analysis_exploration(&mut Tx::default());
            } else {
                state.start_automatic_analysis_exploration(&mut Tx::default());
            }
            let exploration = state.analysis.exploration.as_mut().unwrap();
            let mut successor = exploration.snapshot.clone().unwrap();
            successor.context.previous_job_id = Some(successor.run.job_id.clone());
            successor.run.job_id = "next-lens".to_owned();
            successor.run.lens = Lens::Spectrum;
            successor.publication = Some(PublishedProduct::new(
                successor.run.lens,
                successor.run.job_id.clone(),
            ));
            let mut running = successor.clone();
            running.run.status = RunStatus::Running;
            running.publication = None;
            for receipt in &mut running.run.receipts {
                if receipt.stage > Stage::Ingest {
                    receipt.status = StageStatus::Pending;
                }
            }

            exploration.complete(
                Operation::Start,
                Ok(AnalysisResponse::Exploration(Some(running))),
            );
            assert_eq!(exploration.review_phase, manual.then_some(Phase::Ingest));
            exploration.complete(
                Operation::Read,
                Ok(AnalysisResponse::Exploration(Some(successor))),
            );
            let current = exploration.snapshot.as_ref().unwrap();
            assert_eq!(Phase::current(&current.run), Phase::Publish);
            assert_eq!(exploration.review_phase, manual.then_some(Phase::Ingest));
            assert_eq!(exploration.guided_history().count(), 1);
        }
    }
}
