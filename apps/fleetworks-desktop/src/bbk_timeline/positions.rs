//! A short view of the selected unit's recorded end-of-turn positions.

use fleetworks_contracts::bbk::Cell;
use fleetworks_contracts::bbk::TurnRecord;
use fleetworks_contracts::bbk::UnitView;
use rune::El;
use rune_kit::Kit;

use crate::accessibility::ViewPreferences;
use crate::bbk::Timeline;
use crate::bbk_views;
use crate::material;
use crate::theme::StatusTone;
use crate::ui_components;
use crate::views::heading;
use crate::views::quiet;

const RECENT_TURNS: usize = 6;

enum Entry {
    Snapshot {
        turn: u32,
        cell: Option<Cell>,
        hour: Option<u8>,
    },
    Missing {
        first: u32,
        last: u32,
    },
}

pub(super) struct Trail<'a> {
    unit_id: &'a str,
    unit: Option<&'a UnitView>,
    entries: Vec<Entry>,
}

impl<'a> Trail<'a> {
    pub(super) fn read(timeline: &'a Timeline, turn: &'a TurnRecord) -> Option<Self> {
        let unit_id = turn.unit.as_deref()?;
        let turns = timeline.turns.get(..=timeline.selected)?;
        let board_size = crate::bbk::rules_of(&turn.end).board_size;
        let mut entries = Vec::new();
        let mut newer = turn.turn;
        for record in turns.iter().rev().take(RECENT_TURNS) {
            if newer > record.turn.saturating_add(1) {
                entries.push(Entry::Missing {
                    first: record.turn + 1,
                    last: newer - 1,
                });
            }
            newer = record.turn;
            // An absent position is a gap in this saved projection.
            let view = &record.end;
            let permitted = view.session == timeline.session
                && view.public_view == turn.end.public_view
                && view.perspective == turn.end.perspective
                && view.ruleset_version == turn.end.ruleset_version;
            let cell = if permitted {
                view.unit(unit_id)
                    .map(|unit| unit.cell)
                    .filter(|cell| cell.in_board(board_size))
            } else {
                None
            };
            let hour = if permitted {
                view.environment
                    .as_ref()
                    .map(|environment| environment.hour)
            } else {
                None
            };
            entries.push(Entry::Snapshot {
                turn: record.turn,
                cell,
                hour,
            });
        }
        let unit = turn.end.unit(unit_id);
        Some(Self {
            unit_id,
            unit,
            entries,
        })
    }

    pub(super) fn current_cell(&self) -> Option<Cell> {
        match self.entries.first()? {
            Entry::Snapshot { cell, .. } => *cell,
            Entry::Missing { .. } => None,
        }
    }

    /// Keep the board marks on the contiguous part of the trail.
    pub(super) fn previous_cells(&self) -> Vec<Cell> {
        if self.current_cell().is_none() {
            return Vec::new();
        }
        self.entries
            .iter()
            .skip(1)
            .map_while(|entry| match entry {
                Entry::Snapshot { cell, .. } => *cell,
                Entry::Missing { .. } => None,
            })
            .collect()
    }
}

pub(super) fn coordinate(cell: Cell) -> String {
    // The BBK rulesets use a 14×14 board.
    format!("{}{}", char::from(b'A' + cell.x), u16::from(cell.y) + 1)
}

fn entry_view(entry: &Entry, kit: &Kit) -> El {
    match entry {
        Entry::Snapshot { turn, cell, hour } => {
            let position = cell.map_or_else(|| "Position unavailable".to_owned(), coordinate);
            rune::row()
                .key(format!("bbk-position-{turn}"))
                .role("listitem")
                .w_full()
                .min_w(0.0)
                .gap(4.0)
                .flex_wrap()
                .child(
                    heading(format!("Turn {turn} · {position}"), kit)
                        .key(format!("bbk-position-{turn}-value")),
                )
                .child(rune::spacer())
                .children(hour.map(|hour| {
                    quiet(bbk_views::clock_label(hour), kit)
                        .key(format!("bbk-position-{turn}-clock"))
                }))
        }
        Entry::Missing { first, last } => {
            let message = if first == last {
                format!("Turn {first} · Snapshot unavailable")
            } else {
                format!("Turns {first}–{last} · Snapshots unavailable")
            };
            quiet(message, kit)
                .role("listitem")
                .key(format!("bbk-position-gap-{first}-{last}"))
        }
    }
}

pub(super) fn view(
    turn: &TurnRecord,
    trail: Option<&Trail<'_>>,
    recorded_board: bool,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let header = rune::row()
        .w_full()
        .center_y()
        .flex_wrap()
        .gap(6.0)
        .child(heading(format!("Turn {}", turn.turn), kit).role("heading"))
        .child(rune::spacer())
        .child(ui_components::status_pill(
            "Read only",
            None,
            StatusTone::Neutral,
            kit,
        ));
    let mut panel = rune::col()
        .key("bbk-replay-positions")
        .role("region")
        .label("Recorded positions")
        .w_full()
        .min_w(0.0)
        .padding(10.0)
        .radius(10.0)
        .gap(8.0)
        .child(header);
    if let Some(trail) = trail {
        let actor = match trail.unit {
            Some(unit) => rune::row()
                .gap(6.0)
                .center_y()
                .child(bbk_views::class_avatar(unit.kind, unit.team, 30.0, true))
                .child(
                    rune::col()
                        .grow(1.0)
                        .min_w(0.0)
                        .child(heading(unit.kind.title(), kit))
                        .child(quiet(
                            format!("{} · {}", bbk_views::team_name(unit.team), unit.id),
                            kit,
                        )),
                ),
            None => heading(trail.unit_id, kit),
        };
        let label = if turn.end.public_view {
            "Recent public positions"
        } else {
            "Recent positions in this view"
        };
        panel = panel
            .child(actor)
            .child(heading(label, kit).role("heading"))
            .child(
                rune::col()
                    .key("bbk-position-list")
                    .role("list")
                    .label(label)
                    .w_full()
                    .gap(6.0)
                    .children(trail.entries.iter().map(|entry| entry_view(entry, kit))),
            );
    } else {
        let message = if recorded_board {
            "Select a turn with a recorded unit to inspect its positions."
        } else {
            "Select the turn to return to its recorded positions."
        };
        panel = panel.child(quiet(message, kit));
    }
    material::glass_panel(panel, preferences)
}
