//! Revision-scoped BBK progress and the rolling live turn review.

use std::collections::HashSet;

use fleetworks_contracts::bbk::AutopilotDecision;
use fleetworks_contracts::bbk::AutopilotProgress;
use fleetworks_contracts::bbk::AutopilotProgressEvent;
use fleetworks_contracts::bbk::Command;
use fleetworks_contracts::bbk::CommandReceipt;
use fleetworks_contracts::bbk::Controller;
use fleetworks_contracts::bbk::DecisionSource;
use fleetworks_contracts::bbk::DecisionStage;
use fleetworks_contracts::bbk::EventKind;
use fleetworks_contracts::bbk::EventRecord;
use fleetworks_contracts::bbk::Posture;
use fleetworks_contracts::bbk::SessionStatus;
use fleetworks_contracts::bbk::SessionView;
use fleetworks_contracts::bbk::StageKind;
use fleetworks_contracts::bbk::Team;
use fleetworks_contracts::bbk::TurnRecord;
use fleetworks_contracts::bbk::UnitKind;
use fleetworks_contracts::bbk::UnitView;
use rune::El;
use rune::Icon;
use rune::Transition;
use rune_kit::Kit;
use serde::Serialize;

use crate::accessibility::ViewPreferences;
use crate::app::State;
use crate::bbk;
use crate::bbk_timeline;
use crate::bbk_views;
use crate::icons;
use crate::material;
use crate::theme::StatusTone;
use crate::ui_components;
use crate::ui_components::ActionButton;
use crate::views::quiet;

pub(crate) const TURN_WINDOW: usize = 8;

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Stage {
    Observe,
    Posture,
    Route,
    Execute,
    Published,
}

pub(crate) struct Observation {
    pub(crate) allies: usize,
    pub(crate) enemies: usize,
    pub(crate) bombs: usize,
    pub(crate) fields: usize,
    pub(crate) nearby_enemy_ghosts: usize,
    pub(crate) enemies_in_friendly_fields: usize,
}

impl Observation {
    fn from_view(view: &SessionView, unit: &UnitView) -> Self {
        let allies = view
            .units
            .iter()
            .filter(|other| other.alive && other.team == unit.team && other.id != unit.id)
            .count();
        let enemies: Vec<&UnitView> = view
            .units
            .iter()
            .filter(|other| other.alive && other.team != unit.team)
            .collect();
        let mut fields = 0;
        let mut nearby_enemy_ghosts = 0;
        let mut enemies_in_friendly_fields = 0;
        for banner in view.units.iter().filter(|unit| unit.alive) {
            let Some(field) = banner.field.as_ref().filter(|field| field.active) else {
                continue;
            };
            fields += 1;
            if banner.team == unit.team {
                // One enemy may offer an acquisition opportunity in multiple fields.
                enemies_in_friendly_fields += enemies
                    .iter()
                    .filter(|enemy| banner.cell.distance(enemy.cell) <= field.radius)
                    .count();
            } else if banner.cell.distance(unit.cell) <= field.radius.saturating_add(1) {
                nearby_enemy_ghosts += field.ghosts.iter().filter(|ghost| !ghost.pending).count();
            }
        }
        Self {
            allies,
            enemies: enemies.len(),
            bombs: view.bombs.len(),
            fields,
            nearby_enemy_ghosts,
            enemies_in_friendly_fields,
        }
    }
}

pub(crate) struct NarratedTurn {
    pub(crate) turn: u32,
    revision: u64,
    pub(crate) profile: UnitView,
    pub(crate) observation: Option<Observation>,
    observed_view: Option<Box<SessionView>>,
    published_view: Option<Box<SessionView>>,
    pub(crate) posture: Option<DecisionStage>,
    pub(crate) decision: Option<AutopilotDecision>,
    pub(crate) events: Vec<EventRecord>,
    pub(crate) stage: Option<Stage>,
    pub(crate) hidden_plan: bool,
    pub(crate) interrupted: bool,
    pub(crate) source: Option<DecisionSource>,
}

impl NarratedTurn {
    fn new(turn: u32, profile: &UnitView, view: &SessionView) -> Self {
        Self {
            turn,
            revision: view.revision,
            profile: profile.clone(),
            observation: None,
            observed_view: None,
            published_view: None,
            posture: None,
            decision: None,
            events: Vec::new(),
            stage: None,
            hidden_plan: profile.team != view.perspective,
            interrupted: false,
            source: None,
        }
    }

    fn remember_events(&mut self, events: &[EventRecord]) {
        self.events.extend(
            events
                .iter()
                .filter(|event| event.turn == self.turn)
                .cloned(),
        );
        self.events.sort_by_key(|event| event.seq);
        self.events.dedup_by_key(|event| event.seq);
    }

    fn remember_decision(&mut self, decision: &AutopilotDecision, view: &SessionView) {
        self.source = Some(decision.source);
        let decision = decision.project(view.perspective);
        self.interrupted |= decision.cut_short;
        self.hidden_plan |= decision.hidden;
        self.posture = decision.stage(StageKind::Posture).cloned();
        if let Some(view) = decision
            .policy
            .as_ref()
            .and_then(|policy| policy.observation.as_deref())
        {
            self.observed_view = Some(Box::new(view.clone()));
        }
        self.decision = (!decision.hidden).then_some(decision);
    }
}

#[derive(Default)]
pub(crate) struct Narration {
    pub(crate) turns: Vec<NarratedTurn>,
    pub(crate) selected: Option<u32>,
}

impl Narration {
    pub(crate) fn current(&self, turn: u32) -> Option<&NarratedTurn> {
        let chosen = self.selected.unwrap_or(turn);
        self.turns.iter().find(|record| record.turn == chosen)
    }

    fn ensure(&mut self, turn: u32, profile: &UnitView, view: &SessionView) -> &mut NarratedTurn {
        if let Some(index) = self.turns.iter().position(|record| record.turn == turn) {
            return &mut self.turns[index];
        }
        let index = self.turns.partition_point(|record| record.turn < turn);
        self.turns
            .insert(index, NarratedTurn::new(turn, profile, view));
        &mut self.turns[index]
    }

    fn trim(&mut self, current: u32) {
        let first = current.saturating_sub((TURN_WINDOW - 1) as u32);
        self.turns
            .retain(|turn| turn.turn >= first || self.selected == Some(turn.turn));
    }

    /// Apply the server's cumulative progress to a presentation-only board frame.
    pub(crate) fn progress(
        &mut self,
        view: &SessionView,
        progress: &AutopilotProgress,
    ) -> Option<SessionView> {
        let active = view.active()?;
        if progress.session != view.session
            || progress.revision != view.revision
            || progress.turn != view.turn
            || progress.unit != active.id
            || progress.team != active.team
        {
            return None;
        }
        self.trim(view.turn);
        let record = self.ensure(view.turn, active, view);
        let unit_observed = view.environment.is_some();
        let mut frame = view.clone();
        for event in &progress.events {
            match event {
                AutopilotProgressEvent::Observe { view: observed } => {
                    record.stage = Some(Stage::Observe);
                    if !record.hidden_plan {
                        if let Some(observed) = observed.as_deref().filter(|present| {
                            present.perspective == view.perspective
                                && present.session == view.session
                                && (!unit_observed
                                    || (present.environment.is_some()
                                        && present.turn == view.turn
                                        && present.active_unit == view.active_unit
                                        && present.revision >= frame.revision))
                        }) {
                            if record
                                .decision
                                .as_ref()
                                .is_some_and(|decision| decision.revision < observed.revision)
                            {
                                // A fresh primitive has begun. Do not pair its observation
                                // with the previous revision's posture or choice.
                                record.decision = None;
                                record.posture = None;
                                record.source = None;
                            }
                            let observer = observed.active().unwrap_or(active);
                            record.observation = Some(Observation::from_view(observed, observer));
                            record.observed_view = Some(Box::new(observed.clone()));
                            if unit_observed {
                                frame = observed.clone();
                            }
                        }
                    }
                }
                AutopilotProgressEvent::Posture { stage } => {
                    record.stage = Some(Stage::Posture);
                    if !record.hidden_plan {
                        record.posture.clone_from(stage);
                    }
                }
                AutopilotProgressEvent::Route { decision } => {
                    record.stage = Some(Stage::Route);
                    if let Some(decision) = decision {
                        record.remember_decision(decision, view);
                    }
                }
                AutopilotProgressEvent::Execute { revision, events } => {
                    record.stage = Some(Stage::Execute);
                    record.remember_events(events);
                    if !unit_observed {
                        for event in events.iter().filter(|event| event.turn == view.turn) {
                            frame.apply_recorded(&event.kind);
                        }
                        frame.revision = *revision;
                    }
                }
                AutopilotProgressEvent::Published {
                    interrupted,
                    rejection,
                    ..
                } => {
                    record.stage = Some(Stage::Published);
                    record.interrupted |= *interrupted || rejection.is_some();
                }
            }
        }
        if let Some(profile) = frame.unit(&active.id) {
            record.profile = profile.clone();
        }
        Some(frame)
    }

    pub(crate) fn receipt(&mut self, before: &SessionView, receipt: &CommandReceipt) {
        let Some(unit) = before.active() else {
            return;
        };
        let view = &receipt.view;
        let turn = self.ensure(before.turn, unit, before);
        turn.remember_events(&receipt.events);
        turn.profile = view.unit(&unit.id).unwrap_or(unit).clone();
        turn.interrupted |= receipt.interrupted || receipt.rejection.is_some();
        for decision in receipt.autopilot.iter().filter(|d| d.turn == before.turn) {
            turn.remember_decision(decision, view);
        }
        turn.source = Some(receipt.source);
        turn.stage = Some(if before.turn != view.turn || view.outcome.is_some() {
            turn.published_view = Some(Box::new(view.clone()));
            Stage::Published
        } else {
            Stage::Execute
        });
        self.trim(view.turn);
    }

    pub(crate) fn restore(&mut self, view: &SessionView, history: Vec<TurnRecord>) {
        for recorded in history {
            let Some(profile) = recorded
                .unit
                .as_deref()
                .and_then(|id| recorded.end.unit(id))
            else {
                continue;
            };
            let turn = self.ensure(recorded.turn, profile, view);
            turn.stage = Some(Stage::Published);
            turn.published_view = Some(Box::new(recorded.end.clone()));
            turn.source = Some(recorded.source);
            turn.remember_events(&recorded.events);
            for decision in &recorded.autopilot {
                turn.remember_decision(decision, view);
            }
        }
        self.trim(view.turn);
    }
}

#[derive(Clone, Eq, Hash, PartialEq)]
struct DisclosureKey {
    session: String,
    perspective: Team,
    turn: u32,
    revision: u64,
    row: String,
}

impl DisclosureKey {
    fn new(view: &SessionView, turn: u32, revision: u64, prefix: &str, row: &str) -> Self {
        Self {
            session: view.session.clone(),
            perspective: view.perspective,
            turn,
            revision,
            row: format!("{prefix}{row}"),
        }
    }
}

struct RoutePreview {
    scope: DisclosureKey,
    commands: Vec<Command>,
    alternative: bool,
}

#[derive(Default)]
pub(crate) struct Details {
    expanded: HashSet<DisclosureKey>,
    preview: Option<RoutePreview>,
    pub(crate) focused_route: Option<String>,
}

impl Details {
    fn toggle(&mut self, key: &DisclosureKey) {
        if !self.expanded.remove(key) {
            self.expanded.insert(key.clone());
        }
    }

    pub(crate) fn live_preview(
        &self,
        view: &SessionView,
        revision: u64,
    ) -> Option<(&[Command], bool)> {
        let preview = self.preview.as_ref()?;
        (preview.scope.session == view.session
            && preview.scope.perspective == view.perspective
            && preview.scope.turn == view.turn
            && preview.scope.revision == revision)
            .then_some((preview.commands.as_slice(), preview.alternative))
    }

    pub(crate) fn trim_live(&mut self, view: &SessionView, selected: Option<u32>) {
        let first = view.turn.saturating_sub((TURN_WINDOW - 1) as u32);
        self.expanded.retain(|key| {
            !key.row.starts_with("live-") || key.turn >= first || selected == Some(key.turn)
        });
    }
}

pub(crate) struct DetailScope<'a> {
    state: &'a State,
    view: &'a SessionView,
    turn: u32,
    revision: u64,
    prefix: &'static str,
    recorded_revision: Option<u64>,
    hide_opponent_plants: bool,
    preferences: ViewPreferences,
    kit: &'a Kit,
}

impl<'a> DetailScope<'a> {
    pub(crate) fn timeline(
        state: &'a State,
        view: &'a SessionView,
        turn: u32,
        finished: bool,
        preferences: ViewPreferences,
        kit: &'a Kit,
    ) -> Self {
        Self {
            state,
            view,
            turn,
            revision: view.revision,
            prefix: "history-",
            recorded_revision: None,
            hide_opponent_plants: !finished,
            preferences,
            kit,
        }
    }

    fn key(&self, element: &str, revision: u64) -> DisclosureKey {
        DisclosureKey::new(self.view, self.turn, revision, self.prefix, element)
    }

    fn element_key(&self, id: &str) -> String {
        match self.recorded_revision {
            Some(revision) => {
                let suffix = id.strip_prefix("bbk-").unwrap_or(id);
                format!("bbk-decision-{revision}-{suffix}")
            }
            None => id.to_owned(),
        }
    }

    fn heading(&self, key: DisclosureKey, element: &str, label: &str, summary: El) -> (bool, El) {
        let open = self.state.bbk.details.expanded.contains(&key);
        let activate = key.clone();
        let element = self.element_key(element);
        let activate_element = element.clone();
        let heading = rune::row()
            .key(element.clone())
            .role("button")
            .label(label.to_owned())
            .expanded(open)
            .focusable(true)
            .focus_ring(2.0, 0.0, self.kit.c.border_focus)
            .w_full()
            .min_w(0.0)
            .min_h(26.0)
            .radius(5.0)
            .hover(self.kit.c.layer_02)
            .center_y()
            .gap(5.0)
            .px(4.0)
            .child(summary.grow(1.0).min_w(0.0))
            .child(
                rune::icon(
                    if open {
                        &icons::CHEVRON_DOWN
                    } else {
                        &icons::CHEVRON_RIGHT
                    },
                    11.0,
                )
                .color(self.kit.c.text_muted)
                .a11y_hidden(),
            )
            .on_press_tx(move |state: &mut State, tx| {
                state.bbk.details.toggle(&activate);
                tx.keep_on_screen(activate_element.as_str());
            })
            .on_key(move |state: &mut State, event, tx| {
                if event.key == rune::Key::Enter && event.mods == rune::Mods::default() {
                    state.bbk.details.toggle(&key);
                    tx.keep_on_screen(element.as_str());
                    return true;
                }
                false
            });
        (open, heading)
    }

    fn wrap(&self, id: &str, heading: El, body: Option<El>) -> El {
        let mut wrapper = rune::col().w_full().min_w(0.0).gap(3.0).child(heading);
        if !self.preferences.reduced_motion {
            wrapper = wrapper.growth(rune::GrowthSpec::default());
        }
        wrapper.children(body.map(|body| {
            rune::col()
                .key(self.element_key(&format!("{id}-inline")))
                .w_full()
                .min_w(0.0)
                .padding(5.0)
                .radius(5.0)
                .gap(4.0)
                .fill(self.kit.c.layer_02)
                .transition(motion(self.preferences, Transition::opacity()))
                .child(body)
        }))
    }

    fn row(
        &self,
        id: &str,
        revision: u64,
        label: &str,
        summary: El,
        body: impl FnOnce() -> El,
    ) -> El {
        let (open, head) = self.heading(self.key(id, revision), id, label, summary);
        self.wrap(id, head, open.then(body))
    }

    fn raw<T: Serialize>(&self, id: &str, caption: &str, value: Option<&T>) -> El {
        let Some(raw) = value.and_then(|value| serde_json::to_string_pretty(value).ok()) else {
            return quiet("Not recorded", self.kit);
        };
        let id = self.element_key(id);
        rune::col()
            .w_full()
            .min_w(0.0)
            .gap(4.0)
            .child(quiet(caption.to_owned(), self.kit))
            .child(
                rune::col()
                    .key(format!("{id}-raw-scroll"))
                    .w_full()
                    .min_w(0.0)
                    .max_h(140.0)
                    .scroll(rune::ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(
                        rune::text(raw.clone())
                            .key(format!("{id}-raw"))
                            .w_full()
                            .min_w(0.0)
                            .font(self.kit.ty.mono)
                            .color(self.kit.c.text_muted)
                            .selectable(true)
                            .wrap(),
                    ),
            )
            .child(
                ActionButton::new("Copy raw value")
                    .key(format!("{id}-copy"))
                    .on_press_tx(move |_state: &mut State, tx| tx.copy(raw.clone()))
                    .build(self.kit, self.preferences, None),
            )
    }

    pub(crate) fn event(&self, id: &str, event: &EventRecord) -> El {
        if let Some(unit) = self.hidden_planter(&event.kind) {
            return quiet(format!("{unit} plants a bomb"), self.kit).key(id.to_owned());
        }
        let caption = bbk_timeline::event_text(&event.kind);
        self.row(
            id,
            event.revision,
            &caption,
            bbk_timeline::event_caption(&event.kind, self.view, self.kit),
            || self.raw(id, "Committed event", Some(event)),
        )
    }

    fn hidden_planter<'event>(&self, kind: &'event EventKind) -> Option<&'event str> {
        match kind {
            EventKind::BombPlanted { unit, .. }
                if self.hide_opponent_plants
                    && self
                        .view
                        .unit(unit)
                        .is_none_or(|owner| owner.team != self.view.perspective) =>
            {
                Some(unit)
            }
            _ => None,
        }
    }

    fn raw_events(&self, id: &str, caption: &str, events: &[EventRecord]) -> El {
        let visible: Vec<&EventRecord> = events
            .iter()
            .filter(|event| self.hidden_planter(&event.kind).is_none())
            .collect();
        self.raw(id, caption, Some(&visible))
    }

    fn raw_published_view(&self, view: Option<&SessionView>) -> El {
        let redacted = view.filter(|_| self.hide_opponent_plants).map(|view| {
            let mut view = view.clone();
            bbk::hide_archived_opponent_bombs(&mut view);
            view
        });
        self.raw(
            "bbk-publish",
            "Recorded end-of-turn view",
            redacted.as_ref().or(view),
        )
    }

    pub(crate) fn policy(&self, decision: &AutopilotDecision) -> El {
        let id = format!("bbk-decision-{}", decision.revision);
        let caption = bbk_views::decision_summary(decision);
        let recorded = Self {
            recorded_revision: Some(decision.revision),
            ..*self
        };
        self.row(
            &id,
            decision.revision,
            &caption,
            quiet(caption.clone(), self.kit),
            || {
                if recorded.hide_opponent_plants {
                    let mut redacted = decision.clone();
                    if let Some(observed) = redacted
                        .policy
                        .as_mut()
                        .and_then(|policy| policy.observation.as_mut())
                    {
                        bbk::hide_archived_opponent_bombs(observed);
                    }
                    recorded_policy(&recorded, &redacted)
                } else {
                    recorded_policy(&recorded, decision)
                }
            },
        )
    }
}

pub(crate) fn expand_fixture(state: &mut State, turn: u32, revision: u64, row: &str) {
    let Some(view) = state.bbk.view.as_ref() else {
        return;
    };
    state
        .bbk
        .details
        .expanded
        .insert(DisclosureKey::new(view, turn, revision, "live-", row));
}

pub(crate) fn expand_recorded_fixture(
    state: &mut State,
    turn: &TurnRecord,
    revision: u64,
    row: &str,
) {
    state.bbk.details.expanded.insert(DisclosureKey::new(
        &turn.end, turn.turn, revision, "history-", row,
    ));
}

fn motion(preferences: ViewPreferences, effect: Transition) -> Transition {
    if preferences.reduced_motion {
        Transition::none()
    } else {
        effect
    }
}

/// A concise icon/value pair with its full meaning available on hover and to assistive tech.
pub(crate) fn metric(
    icon: &'static Icon,
    value: impl ToString,
    label: &str,
    tone: StatusTone,
    kit: &Kit,
) -> El {
    let value = value.to_string();
    let help = if value.is_empty() {
        label.to_owned()
    } else {
        format!("{label} · {value}")
    };
    rune::row()
        .role("group")
        .label(help.clone())
        .help(help)
        .center_y()
        .gap(4.0)
        .px(5.0)
        .py(3.0)
        .radius(5.0)
        .fill(tone.bg())
        .child(rune::icon(icon, 13.0).color(tone.fg()).a11y_hidden())
        .children((!value.is_empty()).then(|| {
            rune::text(value)
                .font(kit.ty.small_medium)
                .color(kit.c.text_base)
                .a11y_hidden()
        }))
}

pub(crate) fn profile(scope: &DetailScope<'_>, unit: &UnitView, available: bool) -> El {
    let kit = scope.kit;
    let is_auto = unit.controller == Controller::Autopilot && available;
    let controller = if is_auto { "Auto pilot" } else { "Human" };
    let mut stats = rune::row()
        .gap(4.0)
        .flex_wrap()
        .child(metric(
            &icons::HEART,
            unit.health,
            "Health",
            StatusTone::Err,
            kit,
        ))
        .child(metric(
            &icons::BOLT,
            unit.ap,
            "Remaining AP",
            StatusTone::Accent,
            kit,
        ));
    if unit.kind == UnitKind::Knight {
        stats = stats.child(metric(
            &icons::SHIELD_CHECK,
            unit.shield,
            "Shield",
            StatusTone::Info,
            kit,
        ));
    }
    if !unit.alive {
        stats = stats.child(metric(&icons::SKULL, "", "Defeated", StatusTone::Err, kit));
    }
    if let Some(fright) = bbk_views::fright_label(unit.fright) {
        stats = stats.child(metric(&icons::ALERT, "", fright, StatusTone::Warn, kit));
    }
    let mut cards = rune::col()
        .key("bbk-unit-profile")
        .role("group")
        .label("Unit Profile")
        .gap(7.0)
        .w_full()
        .min_w(0.0)
        .child(
            rune::row()
                .gap(8.0)
                .center_y()
                .child(bbk_views::class_avatar(
                    unit.kind, unit.team, 38.0, unit.alive,
                ))
                .child(
                    rune::col()
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            rune::text(format!("{} · {}", unit.kind.title(), unit.id))
                                .color(bbk_views::team_color(unit.team))
                                .font(kit.ty.body_medium)
                                .wrap(),
                        )
                        .child(
                            rune::row()
                                .center_y()
                                .gap(4.0)
                                .label(format!(
                                    "{} · Controller: {controller}",
                                    bbk_views::team_name(unit.team)
                                ))
                                .help(format!(
                                    "{} · Controller: {controller}",
                                    bbk_views::team_name(unit.team)
                                ))
                                .child(
                                    rune::icon(
                                        if is_auto { &icons::CPU } else { &icons::HUMAN },
                                        13.0,
                                    )
                                    .color(kit.c.text_muted)
                                    .a11y_hidden(),
                                )
                                .child(
                                    quiet(
                                        format!(
                                            "{} · {controller}",
                                            bbk_views::team_name(unit.team)
                                        ),
                                        kit,
                                    )
                                    .a11y_hidden(),
                                ),
                        ),
                ),
        )
        .child(stats);
    if let Some(field) = &unit.field {
        let pending = field.ghosts.iter().filter(|ghost| ghost.pending).count();
        let ready = field
            .ghosts
            .iter()
            .filter(|ghost| ghost.ready && !ghost.pending)
            .count();
        let spent = field.ghosts.len() - pending - ready;
        let mut ghosts = rune::row()
            .role("group")
            .label("Banner field and ghosts")
            .gap(4.0)
            .flex_wrap()
            .child(metric(
                if field.active {
                    &icons::FIELD_ACTIVE
                } else {
                    &icons::FIELD
                },
                if field.active { "On" } else { "Off" },
                if field.active {
                    "Field active"
                } else {
                    "Field inactive"
                },
                if field.active {
                    StatusTone::Accent
                } else {
                    StatusTone::Neutral
                },
                kit,
            ))
            .child(metric(
                &icons::GHOST,
                field.ghosts.len(),
                "Total ghosts",
                StatusTone::Violet,
                kit,
            ));
        for (icon, count, label, tone) in [
            (&icons::CHECK, ready, "Ready ghosts", StatusTone::Ok),
            (
                &icons::STOPWATCH,
                spent,
                "Spent entry charges",
                StatusTone::Neutral,
            ),
            (
                &icons::GHOST_PLUS,
                pending,
                "Ghosts ready next turn",
                StatusTone::Warn,
            ),
        ] {
            if count > 0 {
                ghosts = ghosts.child(metric(icon, count, label, tone, kit));
            }
        }
        cards = cards.child(ghosts);
    }
    scope.row(
        "bbk-profile-detail",
        scope.revision,
        "Unit Profile details",
        cards,
        || {
            let rules = crate::bbk::rules_of(scope.view);
            rune::col()
                .w_full()
                .gap(5.0)
                .child(quiet(
                    format!(
                        "Health {}/{} · {} AP",
                        unit.health, rules.start_health, unit.ap
                    ),
                    kit,
                ))
                .child(scope.raw("bbk-profile-detail", "Projected unit state", Some(unit)))
        },
    )
}

fn stage_box(
    scope: &DetailScope<'_>,
    stage: Stage,
    current: Option<Stage>,
    revision: u64,
    details: El,
    raw: impl FnOnce() -> El,
) -> El {
    let kit = scope.kit;
    let (id, title, icon) = match stage {
        Stage::Observe => ("observe", "Observe", &icons::OBSERVE),
        Stage::Posture => ("posture", "Posture", &icons::COMMAND),
        Stage::Route => (
            "route",
            if scope.view.environment.is_some() {
                "Action selection"
            } else {
                "Route selection"
            },
            &icons::ROUTE,
        ),
        Stage::Execute => ("execute", "Execution", &icons::BOLT),
        Stage::Published => ("published", "Published actions", &icons::CHECK),
    };
    let key = format!("bbk-stage-{id}");
    let active = current == Some(stage);
    let compact = current.is_some_and(|current| current > stage)
        && matches!(stage, Stage::Observe | Stage::Posture);
    let heading = if active {
        StatusTone::Accent.fg()
    } else {
        kit.c.text_muted
    };
    let title_row = rune::row()
        .center_y()
        .gap(5.0)
        .child(rune::icon(icon, 14.0).color(heading).a11y_hidden())
        .child(rune::text(title).font(kit.ty.small_medium).color(heading));
    let (expanded, heading) = scope.heading(scope.key(&key, revision), &key, title, title_row);
    let details = if compact {
        scope.wrap(
            &key,
            heading,
            expanded.then(|| rune::col().w_full().gap(4.0).child(details).child(raw())),
        )
    } else {
        rune::col()
            .w_full()
            .gap(5.0)
            .child(scope.wrap(&key, heading, expanded.then(raw)))
            .child(details)
    };
    rune::col()
        .role("group")
        .label(if active {
            format!("{title} · current stage")
        } else {
            title.to_owned()
        })
        .transition(motion(scope.preferences, Transition::opacity()))
        .gap(5.0)
        .w_full()
        .padding(5.0)
        .radius(6.0)
        .fill(if active {
            StatusTone::Accent.bg()
        } else {
            kit.c.layer_01
        })
        .child(details)
}

fn observation_view(observation: &Observation, kit: &Kit) -> El {
    let mut row = rune::row()
        .gap(4.0)
        .flex_wrap()
        .child(metric(
            &icons::HUMAN,
            observation.allies,
            "Other allies",
            StatusTone::Info,
            kit,
        ))
        .child(metric(
            &icons::SWORD,
            observation.enemies,
            "Enemies on the board",
            StatusTone::Err,
            kit,
        ))
        .child(metric(
            &icons::BOMB,
            observation.bombs,
            "Visible bombs",
            StatusTone::Warn,
            kit,
        ))
        .child(metric(
            &icons::FIELD_ACTIVE,
            observation.fields,
            "Active fields",
            StatusTone::Violet,
            kit,
        ));
    if observation.nearby_enemy_ghosts > 0 {
        row = row.child(metric(
            &icons::GHOST,
            observation.nearby_enemy_ghosts,
            "Nearby enemy ghosts",
            StatusTone::Err,
            kit,
        ));
    }
    if observation.enemies_in_friendly_fields > 0 {
        row = row.child(metric(
            &icons::GHOST_PLUS,
            observation.enemies_in_friendly_fields,
            "Potential ghost acquisitions in allied fields",
            StatusTone::Ok,
            kit,
        ));
    }
    row
}

pub(crate) fn posture_view(stage: &DecisionStage, kit: &Kit) -> El {
    let mut row = rune::row().gap(4.0).flex_wrap();
    let mut options = [
        (Posture::Advance, &icons::CHEVRON_RIGHT, "Advance"),
        (Posture::Retreat, &icons::CHEVRON_LEFT, "Retreat"),
        (Posture::EndTurn, &icons::CHECK, "End Turn"),
    ];
    options.sort_by_key(|(posture, _, _)| {
        stage
            .options
            .iter()
            .position(|option| option.label == posture.label())
            .unwrap_or(usize::MAX)
    });
    for (posture, icon, label) in options {
        let selected = stage.choice == posture.label();
        let detail = if selected {
            format!("{label}, selected")
        } else {
            label.to_owned()
        };
        row = row.child(metric(
            icon,
            label,
            &detail,
            if selected {
                StatusTone::Accent
            } else {
                StatusTone::Neutral
            },
            kit,
        ));
    }
    row
}

fn route_view(scope: &DetailScope<'_>, decision: &AutopilotDecision, previewable: bool) -> El {
    let kit = scope.kit;
    let neural = decision.source == DecisionSource::Autopilot && decision.policy.is_some();
    let mut rows = rune::col().gap(4.0).min_w(0.0);
    let Some(stage) = decision.stage(StageKind::Route) else {
        return rows.child(quiet("End Turn", kit));
    };
    for (index, option) in stage.options.iter().enumerate() {
        let chosen = decision.choice.as_deref() == Some(option.label.as_str());
        let score = if neural {
            option
                .logit_milli
                .map(|score| format!("{:.2}", f64::from(score) / 1000.0))
        } else {
            option.planner_score.map(|score| score.to_string())
        };
        let label = if option.label == Posture::EndTurn.label() {
            "End Turn"
        } else {
            &option.label
        };
        let mut chips = rune::row().gap(4.0).flex_wrap().child(metric(
            if chosen { &icons::CHECK } else { &icons::ROUTE },
            format!("{} · {label}", index + 1),
            if chosen {
                "Selected route"
            } else {
                "Candidate route"
            },
            if chosen {
                StatusTone::Accent
            } else {
                StatusTone::Neutral
            },
            kit,
        ));
        if let Some(score) = score {
            chips = chips.child(metric(
                &icons::CPU,
                score,
                if neural {
                    "Policy score"
                } else {
                    "Planner score"
                },
                StatusTone::Neutral,
                kit,
            ));
        }
        let projection = decision.policy.as_ref().and_then(|policy| {
            policy
                .routes
                .iter()
                .find(|route| route.choice == option.label)
        });
        if let Some(projection) = projection {
            chips = chips
                .child(metric(
                    &icons::BOLT,
                    projection.ap_cost,
                    "Projected AP cost",
                    StatusTone::Info,
                    kit,
                ))
                .child(metric(
                    &icons::SWORD,
                    projection.enemy_damage,
                    "Projected damage to enemies",
                    StatusTone::Ok,
                    kit,
                ))
                .child(metric(
                    &icons::ALERT,
                    projection.incoming_threat,
                    "Projected incoming threat",
                    StatusTone::Err,
                    kit,
                ));
            if projection.ally_damage > 0 {
                chips = chips.child(metric(
                    &icons::HEART,
                    projection.ally_damage,
                    "Projected allied damage",
                    StatusTone::Warn,
                    kit,
                ));
            }
            for (ghosts, label, tone) in [
                (
                    projection.allied_ghosts,
                    "Potential allied ghost acquisitions",
                    StatusTone::Ok,
                ),
                (
                    projection.enemy_ghosts,
                    "Potential enemy ghost acquisitions",
                    StatusTone::Err,
                ),
            ] {
                if ghosts > 0 {
                    chips = chips.child(metric(&icons::GHOST_PLUS, ghosts, label, tone, kit));
                }
            }
        }
        let plan = decision
            .plans
            .iter()
            .find(|plan| plan.choice == option.label);
        if let Some(plan) = plan {
            if let Some(destination) = plan.commands.iter().rev().find_map(|command| {
                if let fleetworks_contracts::bbk::Command::Move { to } = command {
                    Some(*to)
                } else {
                    None
                }
            }) {
                chips = chips.child(metric(
                    &icons::ROUTE,
                    destination,
                    "Projected destination",
                    StatusTone::Neutral,
                    kit,
                ));
            }
            chips = chips.help(plan.summary.clone());
        }
        let row_id = format!("bbk-route-{}", option.label);
        let row_key = scope.key(&row_id, decision.revision);
        let candidate = if scope.view.environment.is_some() {
            "Action"
        } else {
            "Route"
        };
        let (open, mut head) = scope.heading(
            row_key.clone(),
            &row_id,
            &format!("{candidate} {label}, rank {}", index + 1),
            chips,
        );
        if previewable {
            if let Some(plan) = plan {
                let commands = plan.commands.clone();
                head = head.on_hover_change(move |state: &mut State, inside, _| {
                    if inside {
                        state.bbk.details.preview = Some(RoutePreview {
                            scope: row_key.clone(),
                            commands: commands.clone(),
                            alternative: !chosen,
                        });
                    } else if state
                        .bbk
                        .details
                        .preview
                        .as_ref()
                        .is_some_and(|preview| preview.scope == row_key)
                    {
                        state.bbk.details.preview = None;
                    }
                });
            }
        }
        rows = rows.child(scope.wrap(
            &row_id,
            head,
            open.then(|| {
                let score = projection
                    .and_then(|projection| projection.raw_score.as_deref())
                    .unwrap_or("Not recorded");
                let planner = option
                    .planner_score
                    .map_or_else(|| "Not recorded".to_owned(), |score| score.to_string());
                let mut raw = rune::col()
                    .gap(5.0)
                    .w_full()
                    .min_w(0.0)
                    .child(
                        quiet(format!("Raw policy score · {score}"), kit)
                            .key(scope.element_key(&format!("{row_id}-score")))
                            .selectable(true),
                    )
                    .child(quiet(format!("Raw planner score · {planner}"), kit))
                    .child(scope.raw(&row_id, "Ordered route payload", plan));
                if let Some(projection) = projection {
                    raw = raw.child(scope.raw(
                        &format!("{row_id}-projection"),
                        "Projected effects and ordered features",
                        Some(projection),
                    ));
                }
                raw
            }),
        ));
    }
    rows
}

fn execution_view(scope: &DetailScope<'_>, record: &NarratedTurn) -> El {
    let kit = scope.kit;
    let mut log = rune::col()
        .key("bbk-recent")
        .role("log")
        .label("Committed actions")
        .gap(4.0);
    for event in record.events.iter().filter(|event| match event.kind {
        EventKind::Action {
            action: fleetworks_contracts::bbk::ActionKind::Attack,
            ..
        } => true,
        EventKind::Action { .. }
        | EventKind::FrightenRoll { success: false, .. }
        | EventKind::SessionCreated { .. }
        | EventKind::TurnStarted { .. } => false,
        _ => true,
    }) {
        log = log.child(
            scope
                .event(&format!("bbk-committed-{}", event.seq), event)
                .transition(motion(
                    scope.preferences,
                    if matches!(event.kind, EventKind::GhostAcquired { .. }) {
                        Transition::scale(0.9)
                    } else {
                        Transition::opacity()
                    },
                )),
        );
    }
    if record.interrupted {
        log = log.child(metric(
            &icons::ALERT,
            "Interrupted",
            "Route interrupted",
            StatusTone::Warn,
            kit,
        ));
    }
    log
}

fn published_view(record: &NarratedTurn, view: &SessionView, kit: &Kit) -> El {
    let mut spent = 0u32;
    let mut dealt = 0u32;
    let mut received = 0u32;
    let mut defeated = 0u32;
    let mut ghosts = 0u32;
    for event in &record.events {
        match &event.kind {
            EventKind::Action { ap_cost, .. } => spent += u32::from(*ap_cost),
            EventKind::Damage {
                target,
                health_loss,
                shield_loss,
                ..
            } => {
                let amount = u32::from(*health_loss) + u32::from(*shield_loss);
                if view
                    .unit(target)
                    .is_some_and(|unit| unit.team == record.profile.team)
                {
                    received += amount;
                } else {
                    dealt += amount;
                }
            }
            EventKind::UnitDefeated { .. } => defeated += 1,
            EventKind::GhostAcquired { .. } => ghosts += 1,
            _ => {}
        }
    }
    let mut summary = rune::row()
        .gap(4.0)
        .flex_wrap()
        .child(metric(
            &icons::BOLT,
            spent,
            "AP spent",
            StatusTone::Info,
            kit,
        ))
        .child(metric(
            &icons::SWORD,
            dealt,
            "Enemy damage",
            StatusTone::Ok,
            kit,
        ))
        .child(metric(
            &icons::HEART,
            received,
            "Allied damage received",
            StatusTone::Err,
            kit,
        ));
    if defeated > 0 {
        summary = summary.child(metric(
            &icons::SKULL,
            defeated,
            "Units defeated",
            StatusTone::Err,
            kit,
        ));
    }
    if ghosts > 0 {
        summary = summary.child(metric(
            &icons::GHOST_PLUS,
            ghosts,
            "Ghosts acquired",
            StatusTone::Violet,
            kit,
        ));
    }
    summary
}

fn pagination(
    narration: &Narration,
    current: u32,
    chosen: u32,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let mut numbers: Vec<_> = narration.turns.iter().map(|record| record.turn).collect();
    if numbers.last().copied() != Some(current) {
        numbers.push(current);
    }
    let adjacent =
        |turn: Option<u32>, label: &'static str, icon: &'static Icon, key: &'static str| {
            ActionButton::icon_only(label, icon)
                .key(key)
                .disabled(turn.is_none())
                .on_press(move |state: &mut State| {
                    if let Some(turn) = turn {
                        state.bbk_select_narration_turn(turn);
                    }
                })
                .build(kit, preferences, None)
        };
    let mut dots = rune::row()
        .key("bbk-turn-dots")
        .role("group")
        .label("Review turns")
        .gap(2.0)
        .center_y()
        .flex_wrap()
        .child(adjacent(
            numbers.iter().copied().rfind(|turn| *turn < chosen),
            "Previous turn",
            &icons::CHEVRON_LEFT,
            "bbk-live-prev",
        ));
    let first = numbers.len().saturating_sub(TURN_WINDOW);
    for &turn in &numbers[first..] {
        let label = if turn == current {
            format!("Turn {turn} · current")
        } else {
            format!("Turn {turn} · completed")
        };
        dots = dots.child(
            rune::row()
                .key(format!("bbk-live-turn-{turn}"))
                .role("button")
                .label(label.clone())
                .help(label)
                .focusable(true)
                .focus_selected(chosen == turn)
                .focus_ring(2.0, 0.0, kit.c.border_focus)
                .size(19.0, 20.0)
                .center()
                .child(
                    rune::row()
                        .size(
                            if chosen == turn { 9.0 } else { 6.0 },
                            if chosen == turn { 9.0 } else { 6.0 },
                        )
                        .radius(5.0)
                        .border(
                            1.0,
                            if turn == current || chosen == turn {
                                StatusTone::Accent.fg()
                            } else {
                                kit.c.text_muted
                            },
                        )
                        .fill(if current == turn {
                            StatusTone::Accent.fg()
                        } else {
                            rune::Color::TRANSPARENT
                        })
                        .a11y_hidden(),
                )
                .on_press(move |state: &mut State| state.bbk_select_narration_turn(turn)),
        );
    }
    dots.child(adjacent(
        numbers.iter().copied().find(|turn| *turn > chosen),
        "Next turn",
        &icons::CHEVRON_RIGHT,
        "bbk-live-next",
    ))
}

fn decision_metadata(scope: &DetailScope<'_>, decision: &AutopilotDecision) -> El {
    let kit = scope.kit;
    let Some(policy) = decision.policy.as_ref() else {
        return quiet("Policy metadata not recorded", kit);
    };
    rune::col()
        .w_full()
        .gap(3.0)
        .child(quiet(
            format!(
                "Decision {} · revision {}",
                decision.decision, decision.revision
            ),
            kit,
        ))
        .child(quiet(
            format!(
                "Ruleset {} · planner {} · features {} · {} ms",
                policy.ruleset, policy.planner_version, policy.feature_schema, policy.latency_ms
            ),
            kit,
        ))
        .child(quiet(
            policy.model_version.map_or_else(
                || "No model checkpoint".to_owned(),
                |version| format!("Checkpoint {version}"),
            ),
            kit,
        ))
        .children(
            policy
                .fallback
                .map(|reason| quiet(format!("Planner fallback · {}", reason.text()), kit)),
        )
        .children(
            policy
                .checksum
                .as_ref()
                .map(|hash| quiet(format!("Checksum {hash}"), kit).selectable(true)),
        )
}

fn posture_details(
    scope: &DetailScope<'_>,
    posture: &DecisionStage,
    decision: Option<&AutopilotDecision>,
) -> El {
    let mut body = rune::col().w_full().gap(4.0);
    for option in &posture.options {
        let prefix = option.label.chars().next();
        let score = decision
            .and_then(|decision| decision.policy.as_ref())
            .and_then(|policy| {
                policy
                    .routes
                    .iter()
                    .find(|route| match option.label.as_str() {
                        "END_TURN" => route.choice == option.label,
                        _ => route.choice.chars().next() == prefix,
                    })
            })
            .and_then(|route| route.raw_score.as_deref())
            .unwrap_or("Not recorded");
        body = body.child(quiet(
            format!("{} · raw score {score}", option.label),
            scope.kit,
        ));
    }
    body.child(scope.raw(
        "bbk-posture",
        "Recorded route-derived ranking",
        Some(posture),
    ))
}

pub(crate) fn recorded_policy(scope: &DetailScope<'_>, decision: &AutopilotDecision) -> El {
    let kit = scope.kit;
    let mut body = rune::col().w_full().gap(5.0);
    if let Some(observed) = decision
        .policy
        .as_ref()
        .and_then(|policy| policy.observation.as_deref())
    {
        body = body.child(stage_box(
            scope,
            Stage::Observe,
            None,
            decision.revision,
            observed.active().map_or_else(rune::row, |unit| {
                observation_view(&Observation::from_view(observed, unit), kit)
            }),
            || {
                scope.raw(
                    "bbk-observe",
                    "Recorded projected board input",
                    Some(observed),
                )
            },
        ));
    }
    if let Some(posture) = decision.stage(StageKind::Posture) {
        body = body.child(stage_box(
            scope,
            Stage::Posture,
            None,
            decision.revision,
            posture_view(posture, kit),
            || posture_details(scope, posture, Some(decision)),
        ));
    }
    body.child(stage_box(
        scope,
        Stage::Route,
        None,
        decision.revision,
        route_view(scope, decision, false),
        || decision_metadata(scope, decision),
    ))
}

pub(crate) fn panel(
    state: &State,
    view: &SessionView,
    scroll_height: Option<f32>,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let narration = &state.bbk.narration;
    let view_turn = view.turn;
    let turn = narration.selected.unwrap_or(view_turn);
    let record = narration.current(view_turn);
    let unit = record
        .map(|record| &record.profile)
        .or_else(|| view.active());
    let scope = DetailScope {
        state,
        view,
        turn,
        revision: record.map_or(view.revision, |record| record.revision),
        prefix: "live-",
        recorded_revision: None,
        hide_opponent_plants: turn != view_turn && view.status != SessionStatus::Finished,
        preferences,
        kit,
    };
    let mut pane = rune::col()
        .key(format!("bbk-narration-{turn}"))
        .w_full()
        .min_w(0.0)
        .gap(6.0)
        .transition(motion(preferences, Transition::push(rune::Edge::Trailing)));
    if let Some(unit) = unit {
        pane = pane.child(profile(&scope, unit, view.autopilot.available));
    }
    let mut stages = rune::col()
        .key(format!("bbk-narration-stages-{turn}"))
        .w_full()
        .min_w(0.0)
        .gap(5.0);
    if let Some(record) = record {
        if let Some(source) = record
            .source
            .filter(|_| record.profile.controller == Controller::Autopilot)
        {
            let (label, tone) = if view.environment.is_some() && source == DecisionSource::Fallback
            {
                ("Deterministic planner", StatusTone::Neutral)
            } else if source == DecisionSource::Fallback {
                ("Planner fallback", StatusTone::Warn)
            } else if record
                .decision
                .as_ref()
                .is_none_or(|decision| decision.policy.is_none())
            {
                ("Auto pilot", StatusTone::Neutral)
            } else {
                ("Policy network", StatusTone::Accent)
            };
            if let Some(decision) = &record.decision {
                stages = stages.child(scope.row(
                    "bbk-narration-source",
                    decision.revision,
                    label,
                    ui_components::status_pill(label, Some(&icons::CPU), tone, kit),
                    || decision_metadata(&scope, decision),
                ));
            } else {
                stages = stages.child(
                    ui_components::status_pill(label, Some(&icons::CPU), tone, kit)
                        .key("bbk-narration-source"),
                );
            }
        }
        if !record.hidden_plan {
            if let Some(evidence) = record.decision.as_ref().and_then(|decision| {
                crate::bbk_timeline::interpretation::Evidence::from_decision(
                    decision,
                    view,
                    turn,
                    &record.profile.id,
                )
            }) {
                stages = stages.child(evidence.live(kit));
            }
        }
        if let Some(observation) = &record.observation {
            stages = stages.child(stage_box(
                &scope,
                Stage::Observe,
                record.stage,
                scope.revision,
                observation_view(observation, kit),
                || {
                    scope.raw(
                        "bbk-observe",
                        "Authorized projected board input",
                        record.observed_view.as_deref(),
                    )
                },
            ));
        } else if record.hidden_plan
            && record.profile.controller == Controller::Autopilot
            && record.stage.is_some()
        {
            stages =
                stages.child(quiet("Opponent’s plan hidden", kit).key("bbk-autopilot-opponent"));
        }
        let decision_revision = record
            .decision
            .as_ref()
            .map_or(scope.revision, |decision| decision.revision);
        if let Some(posture) = &record.posture {
            stages = stages.child(stage_box(
                &scope,
                Stage::Posture,
                record.stage,
                decision_revision,
                posture_view(posture, kit),
                || posture_details(&scope, posture, record.decision.as_ref()),
            ));
        }
        if let Some(decision) = &record.decision {
            stages = stages.child(stage_box(
                &scope,
                Stage::Route,
                record.stage,
                decision.revision,
                route_view(
                    &scope,
                    decision,
                    record.stage == Some(Stage::Route) && turn == view.turn,
                ),
                || decision_metadata(&scope, decision),
            ));
        }
        if !record.events.is_empty() || record.interrupted {
            stages = stages.child(stage_box(
                &scope,
                Stage::Execute,
                record.stage,
                scope.revision,
                execution_view(&scope, record),
                || scope.raw_events("bbk-execute", "Committed execution events", &record.events),
            ));
        }
        if record.stage == Some(Stage::Published) {
            stages = stages.child(stage_box(
                &scope,
                Stage::Published,
                record.stage,
                scope.revision,
                published_view(record, view, kit),
                || {
                    rune::col()
                        .w_full()
                        .gap(4.0)
                        .child(scope.raw_published_view(record.published_view.as_deref()))
                        .child(scope.raw_events(
                            "bbk-publish-events",
                            "Published events",
                            &record.events,
                        ))
                },
            ));
        }
    }
    if view.turn == turn {
        if let Some(outcome) = view.outcome {
            stages = stages.child(
                ui_components::status_pill(
                    bbk_views::outcome_text(outcome),
                    Some(&icons::CHECK),
                    StatusTone::Ok,
                    kit,
                )
                .key("bbk-outcome"),
            );
        } else if view.status == fleetworks_contracts::bbk::SessionStatus::Paused {
            stages = stages.child(
                ui_components::status_pill("Paused", None, StatusTone::Neutral, kit)
                    .key("bbk-paused"),
            );
        }
    }
    if let Some(height) = scroll_height {
        stages = stages
            .max_h(height)
            .scroll(rune::ScrollSpec {
                stick_bottom: false,
            })
            .scroll_anchor();
    }
    pane = pane.child(stages);
    material::glass_panel(
        rune::col()
            .key("bbk-side")
            .w_full()
            .min_w(0.0)
            .gap(5.0)
            .padding(8.0)
            .radius(8.0)
            .child(
                rune::col()
                    .w_full()
                    .min_w(0.0)
                    .clip_rounded(0.0)
                    .child(pane),
            )
            .child(
                rune::row()
                    .gap(4.0)
                    .center_y()
                    .flex_wrap()
                    .child(quiet(format!("Turn {turn}"), kit).key("bbk-review-turn"))
                    .child(pagination(narration, view.turn, turn, preferences, kit))
                    .children((turn != view.turn).then(|| {
                        ActionButton::new("Return to Live")
                            .key("bbk-return-live")
                            .icon(&icons::CHEVRON_RIGHT)
                            .on_press(move |state: &mut State| {
                                state.bbk_select_narration_turn(view_turn)
                            })
                            .build(kit, preferences, None)
                    })),
            ),
        preferences,
    )
}
