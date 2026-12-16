//! A read-only interpretation of the recorded choice. The decision is the only
//! source for the explanation. Events and the end snapshot are outcomes, never inputs.

use fleetworks_contracts::bbk::AutopilotDecision;
use fleetworks_contracts::bbk::Command;
use fleetworks_contracts::bbk::DecisionSource;
use fleetworks_contracts::bbk::PlanView;
use fleetworks_contracts::bbk::PolicyDecision;
use fleetworks_contracts::bbk::RouteProjection;
use fleetworks_contracts::bbk::Ruleset;
use fleetworks_contracts::bbk::SessionView;
use fleetworks_contracts::bbk::TurnRecord;
use rune::El;
use rune_kit::Kit;

use crate::accessibility::ViewPreferences;
use crate::app::State;
use crate::bbk::Timeline;
use crate::bbk_views::step_text;
use crate::theme::StatusTone;
use crate::ui_components::status_pill;
use crate::ui_components::ActionButton;
use crate::views::heading;
use crate::views::line;
use crate::views::quiet;

struct OptionFacts<'a> {
    choice: &'a str,
    commands: &'a [Command],
    ap_cost: u8,
    projection: Option<&'a RouteProjection>,
}

impl<'a> OptionFacts<'a> {
    // V4 records one command per option. Its receipt deliberately omits
    // legacy damage and threat projections. The saved rules still give AP.
    fn read(plan: &'a PlanView, policy: &'a PolicyDecision, view: &SessionView) -> Option<Self> {
        let projection = policy
            .routes
            .iter()
            .find(|route| route.choice == plan.choice);
        let unit = view.active()?;
        let ap_cost = match projection {
            Some(route) => route.ap_cost,
            None => {
                let [command] = plan.commands.as_slice() else {
                    return None;
                };
                if matches!(command, Command::Move { .. }) && unit.free_steps > 0 {
                    0
                } else {
                    Ruleset::for_version(policy.ruleset)?
                        .action_cost(command.kind())
                        .unwrap_or(0)
                }
            }
        };
        if plan.commands.is_empty() || ap_cost > unit.ap {
            return None;
        }
        Some(Self {
            choice: &plan.choice,
            commands: &plan.commands,
            ap_cost,
            projection,
        })
    }

    fn description(&self) -> String {
        self.commands
            .iter()
            .map(step_text)
            .collect::<Vec<_>>()
            .join(" → ")
    }

    fn cost(&self) -> String {
        let mut cost = format!("{} AP", self.ap_cost);
        if let Some(projection) = self.projection {
            cost.push_str(&format!(
                " · {} incoming threat",
                projection.incoming_threat
            ));
        }
        cost
    }

    fn projections(&self) -> String {
        self.projection.map_or_else(String::new, |p| {
            format!(
                " · {} enemy damage · {} allied damage",
                p.enemy_damage, p.ally_damage
            )
        })
    }

    fn comparison(&self, other: &Self) -> String {
        format!(
            "{} costs {}. {} ({}) costs {}.",
            self.choice,
            self.cost(),
            other.choice,
            other.description(),
            other.cost()
        )
    }
}

pub(crate) struct Evidence<'a> {
    decision: &'a AutopilotDecision,
    policy: &'a PolicyDecision,
    observed: &'a SessionView,
    chosen: usize,
    options: Vec<OptionFacts<'a>>,
}

pub(crate) fn authorized_observation<'a>(
    decision: &'a AutopilotDecision,
    viewer: &SessionView,
    turn: u32,
    unit: &str,
) -> Option<(&'a PolicyDecision, &'a SessionView)> {
    let policy = decision.policy.as_ref()?;
    let observed = policy.observation.as_deref()?;
    let active = observed.active()?;
    if decision.hidden
        || viewer.public_view
        || observed.public_view
        || !super::is_autopilot(decision.source)
        || decision.team != viewer.perspective
        || observed.perspective != decision.team
        || active.team != decision.team
        || active.id != decision.unit
        || decision.unit != unit
        || decision.turn != turn
        || observed.turn != turn
        || observed.revision != decision.revision
        || observed.session != viewer.session
        || observed.ruleset_version != policy.ruleset
        || viewer.ruleset_version != policy.ruleset
        || observed
            .environment
            .as_ref()
            .is_some_and(|env| env.observer.as_deref() != Some(unit))
    {
        return None;
    }
    Some((policy, observed))
}

impl<'a> Evidence<'a> {
    pub(crate) fn from_decision(
        decision: &'a AutopilotDecision,
        viewer: &SessionView,
        turn: u32,
        unit: &str,
    ) -> Option<Self> {
        let (policy, observed) = authorized_observation(decision, viewer, turn, unit)?;
        let options = decision
            .plans
            .iter()
            .filter(|plan| {
                decision
                    .plans
                    .iter()
                    .filter(|other| other.choice == plan.choice)
                    .count()
                    == 1
            })
            .filter_map(|plan| OptionFacts::read(plan, policy, observed))
            .collect::<Vec<_>>();
        let chosen = options
            .iter()
            .position(|route| Some(route.choice) == decision.choice.as_deref())?;
        Some(Self {
            decision,
            policy,
            observed,
            chosen,
            options,
        })
    }

    fn source(&self) -> String {
        if let Some(reason) = self.policy.fallback {
            format!("Planner · {}", reason.text())
        } else if self.decision.source == DecisionSource::Fallback {
            "Deterministic planner".into()
        } else if let Some(version) = self.policy.model_version {
            format!("Policy v{version}")
        } else {
            "Auto pilot".into()
        }
    }

    fn summary(&self, kit: &Kit) -> El {
        let choice = &self.options[self.chosen];
        let Some(unit) = self.observed.active() else {
            return rune::col();
        };
        let mut block = rune::col()
            .w_full()
            .min_w(0.0)
            .gap(5.0)
            .child(
                quiet(
                    format!(
                        "{} · revision {} · {} ms",
                        self.source(),
                        self.decision.revision,
                        self.policy.latency_ms
                    ),
                    kit,
                )
                .key("bbk-why-source"),
            )
            .child(
                line(
                    format!("{} at {} · {} AP", unit.id, unit.cell, unit.ap),
                    kit,
                )
                .key("bbk-why-observation"),
            )
            .child(
                heading(
                    format!("Chose {} · {}", choice.choice, choice.description()),
                    kit,
                )
                .key("bbk-why-choice"),
            )
            .child(
                quiet(
                    format!(
                        "Projected · {} AP left{}",
                        unit.ap - choice.ap_cost,
                        choice.projections()
                    ),
                    kit,
                )
                .key("bbk-why-estimate"),
            );
        // Use only the authorized observation and the recorded projection. One tile per AP.
        if unit.ap > 0 && unit.ap <= 12 {
            let caption = format!(
                "Planned action points · {} of {} used",
                choice.ap_cost, unit.ap
            );
            let tiles = rune::row()
                .key("bbk-why-ap-budget")
                .w_full()
                .role("group")
                .label(caption.clone())
                .gap(4.0)
                .children((0..unit.ap).map(|i| {
                    rune::el()
                        .h(8.0)
                        .grow(1.0)
                        .min_w(0.0)
                        .radius(2.0)
                        .fill(if i < choice.ap_cost {
                            crate::theme::StatusTone::Cyan.fg()
                        } else {
                            kit.c.layer_02
                        })
                        .a11y_hidden()
                }));
            block = block.child(quiet(caption, kit).wrap()).child(tiles);
        }
        if let Some(other) = self.options.iter().find(|other| {
            other.ap_cost != choice.ap_cost
                || other.projection.map(|p| p.incoming_threat)
                    != choice.projection.map(|p| p.incoming_threat)
        }) {
            block = block.child(line(choice.comparison(other), kit).key("bbk-why-tradeoff"));
        }
        if let Some(reason) = self
            .decision
            .reason_text
            .as_deref()
            .filter(|_| self.decision.source == DecisionSource::Fallback)
        {
            block = block.child(
                quiet(format!("Planner reason · {reason}"), kit)
                    .key("bbk-why-reason")
                    .wrap_anywhere(),
            );
        } else {
            block = block.child(
                quiet(
                    "No reason was recorded. The comparison uses saved options.",
                    kit,
                )
                .key("bbk-why-no-reason"),
            );
        }
        block
    }

    pub(crate) fn live(&self, kit: &Kit) -> El {
        rune::col()
            .key("bbk-live-why")
            .w_full()
            .min_w(0.0)
            .gap(4.0)
            .child(heading("Why this move?", kit).role("heading"))
            .child(self.summary(kit))
    }
}

pub(super) struct Review<'a> {
    turn: &'a TurnRecord,
    evidence: Option<Evidence<'a>>,
    preview: Option<usize>,
}

impl<'a> Review<'a> {
    pub(super) fn new(turn: &'a TurnRecord, timeline: &Timeline) -> Self {
        let decision = match timeline.decision_revision {
            Some(revision) => turn
                .autopilot
                .iter()
                .find(|decision| decision.revision == revision),
            None => turn.autopilot.last(),
        };
        let evidence = decision
            .filter(|_| super::is_autopilot(turn.source) && turn.end.session == timeline.session)
            .and_then(|decision| {
                Evidence::from_decision(decision, &turn.end, turn.turn, turn.unit.as_deref()?)
            });
        let preview = timeline.preview_route.filter(|index| {
            evidence
                .as_ref()
                .and_then(|record| record.options.get(*index))
                .is_some()
        });
        Self {
            turn,
            evidence,
            preview,
        }
    }

    pub(super) fn preview(&self) -> Option<(&SessionView, &[Command], bool)> {
        let evidence = self.evidence.as_ref()?;
        let index = self.preview?;
        let commands = evidence.options.get(index)?.commands;
        Some((evidence.observed, commands, index != evidence.chosen))
    }

    fn unavailable(&self) -> &'static str {
        if self.turn.turn == 0 {
            "Initial deployment. Choose a turn to inspect its actions."
        } else if self.turn.end.public_view {
            "Public replay shows visible events only. Private options are hidden."
        } else if self.turn.source == DecisionSource::Manual {
            "Manual turn. Review the action log for recorded moves."
        } else if self
            .turn
            .autopilot
            .iter()
            .any(|decision| decision.hidden || decision.team != self.turn.end.perspective)
        {
            "The acting side’s options are private. Only visible events are shown."
        } else {
            "No matching decision evidence for this turn. Review the recorded events below."
        }
    }

    pub(super) fn card(&self, preferences: ViewPreferences, kit: &Kit) -> El {
        let mut card = rune::col()
            .key("bbk-why")
            .w_full()
            .min_w(0.0)
            .gap(7.0)
            .child(
                crate::presentation::lesson_heading(
                    if self.preview.is_some() {
                        "How do the options compare?"
                    } else {
                        "Why this move?"
                    },
                    kit,
                )
                .key("bbk-replay-inspector-heading"),
            );
        if self.turn.autopilot.len() > 1 && !self.turn.end.public_view {
            let mut picks = rune::row().gap(5.0).flex_wrap();
            for (index, decision) in self.turn.autopilot.iter().enumerate() {
                if decision.hidden || decision.team != self.turn.end.perspective {
                    continue;
                }
                let revision = decision.revision;
                picks = picks.child(
                    ActionButton::new(format!("Decision {}", index + 1))
                        .key(format!("bbk-why-decision-{revision}"))
                        .disabled(
                            self.evidence
                                .as_ref()
                                .is_some_and(|record| record.decision.revision == revision),
                        )
                        .on_press(move |state: &mut State| {
                            if let Some(timeline) = &mut state.bbk.timeline {
                                timeline.playing = false;
                                timeline.event = None;
                                timeline.decision_revision = Some(revision);
                                timeline.preview_route = None;
                            }
                        })
                        .build(kit, preferences, None),
                );
            }
            card = card.child(picks);
        }
        let Some(record) = &self.evidence else {
            return card.child(quiet(self.unavailable(), kit).key("bbk-why-unavailable"));
        };
        let revision = record.decision.revision;
        let preview = self.preview.is_none().then_some(record.chosen);
        let toggle = ActionButton::new(if self.preview.is_some() {
            "Back to outcome"
        } else {
            "Compare options"
        })
        .key("bbk-why-compare")
        .on_press(move |state: &mut State| {
            if let Some(timeline) = &mut state.bbk.timeline {
                timeline.playing = false;
                timeline.event = None;
                timeline.decision_revision = Some(revision);
                timeline.preview_route = preview;
                timeline.details_only = false;
            }
        })
        .build(kit, preferences, None);
        let evidence_link = ActionButton::new("View record")
            .key("bbk-why-record")
            .on_press_tx(move |state: &mut State, tx| {
                if let Some(timeline) = &mut state.bbk.timeline {
                    timeline.playing = false;
                    if let Some(turn) = timeline.current() {
                        let key = format!("bbk-decision-{revision}");
                        state.bbk.details.open_recorded(turn, revision, &key);
                        tx.scroll_key_to(key.clone(), 10.0);
                        tx.focus(key, tx.focus_visible());
                    }
                }
            })
            .build(kit, preferences, None);
        let controls = rune::row()
            .gap(6.0)
            .flex_wrap()
            .child(toggle)
            .child(evidence_link);
        if let Some(index) = self.preview {
            let route = &record.options[index];
            let chosen = &record.options[record.chosen];
            let badge = if index == record.chosen {
                "Chosen route · projected"
            } else {
                "Unplayed alternative"
            };
            card = card
                .child(status_pill(badge, None, StatusTone::Accent, kit).key("bbk-why-preview"))
                .child(heading(
                    format!("{} · {}", route.choice, route.description()),
                    kit,
                ))
                .child(
                    quiet(
                        format!("Projection · {}{}", route.cost(), route.projections()),
                        kit,
                    )
                    .key("bbk-why-preview-facts"),
                );
            if index != record.chosen {
                card = card.child(line(route.comparison(chosen), kit));
            }
            card = card.child(controls);
            for (i, option) in record.options.iter().enumerate() {
                let mark = if i == record.chosen { " · chosen" } else { "" };
                let label = format!("{} · {} AP{mark}", option.choice, option.ap_cost);
                card = card.child(
                    rune::col()
                        .w_full()
                        .min_w(0.0)
                        .gap(3.0)
                        .child(
                            ActionButton::new(label)
                                .key(format!("bbk-why-route-{i}"))
                                .disabled(i == index)
                                .on_press(move |state: &mut State| {
                                    if let Some(timeline) = &mut state.bbk.timeline {
                                        timeline.preview_route = Some(i);
                                        timeline.playing = false;
                                    }
                                })
                                .build(kit, preferences, None),
                        )
                        .child(quiet(option.description(), kit)),
                );
            }
            card
        } else {
            let outcome = if record.decision.cut_short {
                "Route interrupted"
            } else {
                "Recorded execution"
            };
            card.child(record.summary(kit)).child(controls).child(
                heading(
                    format!("{outcome} · {} steps ran", record.decision.ran),
                    kit,
                )
                .key("bbk-why-outcome"),
            )
        }
    }
}
