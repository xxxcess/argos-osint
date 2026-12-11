use std::cmp::Ordering;
use std::collections::BTreeMap;

use fleetworks_contracts::bbk::BoardEnvironment;
use fleetworks_contracts::bbk::Cell;
use fleetworks_contracts::bbk::Controller;
use fleetworks_contracts::bbk::GameMode;
use fleetworks_contracts::bbk::Outcome;
use fleetworks_contracts::bbk::RememberedBomb;
use fleetworks_contracts::bbk::RememberedContact;
use fleetworks_contracts::bbk::SimulationConfig;
use fleetworks_contracts::bbk::Team;
use fleetworks_contracts::bbk::RULESET_V4;
use serde::Deserialize;
use serde::Serialize;

use super::rules::Bomb;
use super::rules::Rng;
use super::rules::Unit;

const BOARD: u8 = RULESET_V4.board_size;
const OBJECTIVE_HORIZON: u32 = 60;
const VISION_BY_PHASE: [u8; 12] = [5, 5, 6, 6, 7, 7, 8, 7, 7, 6, 6, 5];

/// One bit per cell of the fixed simulation board.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct CellMask([u16; BOARD as usize]);

impl CellMask {
    fn insert(&mut self, cell: Cell) -> bool {
        let row = &mut self.0[usize::from(cell.y)];
        let bit = 1 << cell.x;
        let inserted = *row & bit == 0;
        *row |= bit;
        inserted
    }

    pub(super) fn contains(self, cell: Cell) -> bool {
        cell.in_board(BOARD) && self.0[usize::from(cell.y)] & (1 << cell.x) != 0
    }

    fn iter(self) -> impl Iterator<Item = Cell> {
        board_cells().filter(move |&cell| self.contains(cell))
    }

    fn extend(&mut self, cells: Self) {
        for (row, new) in self.0.iter_mut().zip(cells.0) {
            *row |= new;
        }
    }

    fn count(self) -> u16 {
        self.0.iter().map(|row| row.count_ones() as u16).sum()
    }

    fn difference(mut self, cells: Self) -> Self {
        for (row, remove) in self.0.iter_mut().zip(cells.0) {
            *row &= !remove;
        }
        self
    }
}

fn board_cells() -> impl Iterator<Item = Cell> {
    (0..BOARD).flat_map(|y| (0..BOARD).map(move |x| Cell::new(x, y)))
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
struct UnitMemory {
    known: CellMask,
    contacts: BTreeMap<String, RememberedContact>,
    bombs: Vec<RememberedBomb>,
}

/// Deterministic, private state stored with a version-4 board snapshot.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct Environment {
    config: SimulationConfig,
    completed_turns: u32,
    structures: Vec<Vec<Cell>>,
    blocked: CellMask,
    scores: [u16; 2],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    discovered: Option<[CellMask; 2]>,
    memories: BTreeMap<String, UnitMemory>,
}

impl Environment {
    pub(super) fn new(config: SimulationConfig, seed: u64) -> Self {
        let (structures, blocked) = generate_structures(seed);
        Self {
            config,
            completed_turns: 0,
            structures,
            blocked,
            scores: [0; 2],
            discovered: (config.mode == GameMode::Discovery).then_some([CellMask::default(); 2]),
            memories: BTreeMap::new(),
        }
    }

    fn hour(&self) -> u8 {
        ((u32::from(self.config.initial_hour) + 2 * (self.completed_turns % 12)) % 24) as u8
    }

    fn sight_radius(&self) -> u8 {
        VISION_BY_PHASE[usize::from(self.hour() / 2)]
    }

    pub(super) fn blocked(&self, cell: Cell) -> bool {
        self.blocked.contains(cell)
    }

    pub(super) fn clear_line(&self, from: Cell, to: Cell) -> bool {
        from.has_clear_line(to, |cell| self.blocked(cell))
    }

    pub(super) fn visible_cells(&self, observer: &Unit) -> CellMask {
        let mut visible = CellMask::default();
        if !observer.alive {
            return visible;
        }
        let radius = self.sight_radius();
        let origin = observer.cell;
        for cell in board_cells() {
            if origin.distance(cell) <= radius && self.clear_line(origin, cell) {
                visible.insert(cell);
            }
        }
        visible
    }

    pub(super) fn refresh(&mut self, units: &[Unit], bombs: &[Bomb], turn: u32) {
        for observer in units.iter().filter(|unit| unit.alive) {
            let visible = self.visible_cells(observer);
            let memory = self.memories.entry(observer.id.clone()).or_default();
            memory.known.extend(visible);
            for unit in units.iter().filter(|unit| unit.id != observer.id) {
                if unit.alive && visible.contains(unit.cell) {
                    memory.contacts.insert(
                        unit.id.clone(),
                        RememberedContact {
                            unit: unit.id.clone(),
                            team: unit.team,
                            kind: unit.kind,
                            cell: unit.cell,
                            turn,
                        },
                    );
                } else if memory
                    .contacts
                    .get(&unit.id)
                    .is_some_and(|contact| visible.contains(contact.cell))
                {
                    // This observer can see that the previous position is empty.
                    memory.contacts.remove(&unit.id);
                }
            }
            memory.bombs.retain(|contact| {
                contact.fuse_ends_turn >= turn
                    && (contact.turn != turn
                        || !visible.contains(contact.cell)
                        || bombs.iter().any(|bomb| {
                            bomb.planted_turn == turn
                                && bomb.cell == contact.cell
                                && bomb.team == contact.team
                        }))
            });
            for bomb in bombs
                .iter()
                .filter(|bomb| bomb.planted_turn == turn && visible.contains(bomb.cell))
            {
                let contact = RememberedBomb {
                    cell: bomb.cell,
                    team: bomb.team,
                    turn,
                    fuse_ends_turn: bomb.fuse_ends_turn,
                };
                if !memory.bombs.contains(&contact) {
                    memory.bombs.push(contact);
                }
            }
            if let Some(discovered) = &mut self.discovered {
                let team = observer.team.index();
                discovered[team].extend(visible.difference(self.blocked));
                self.scores[team] = discovered[team].count();
            }
        }
    }

    /// Close exactly one unit turn and update the selected objective.
    pub(super) fn complete_turn(&mut self, units: &[Unit]) {
        self.completed_turns += 1;
        if self.config.mode != GameMode::Control || !self.completed_turns.is_multiple_of(2) {
            return;
        }
        let zone = control_zone();
        let mut occupied = [false; 2];
        for unit in units
            .iter()
            .filter(|unit| unit.alive && zone.contains(&unit.cell))
        {
            occupied[unit.team.index()] = true;
        }
        match occupied {
            [true, false] => self.scores[Team::P1.index()] += 1,
            [false, true] => self.scores[Team::P2.index()] += 1,
            _ => {}
        }
    }

    pub(super) fn classic(&self) -> bool {
        self.config.mode == GameMode::Classic
    }

    pub(super) fn objective_outcome(&self) -> Option<Outcome> {
        if self.classic() || self.completed_turns < OBJECTIVE_HORIZON {
            return None;
        }
        Some(match self.scores[0].cmp(&self.scores[1]) {
            Ordering::Greater => Outcome::Winner { team: Team::P1 },
            Ordering::Less => Outcome::Winner { team: Team::P2 },
            Ordering::Equal => Outcome::Draw,
        })
    }

    pub(super) fn project(
        &self,
        observer: Option<&Unit>,
        visible: CellMask,
        visible_units: &[&Unit],
        active_controller: Option<Controller>,
        turn: u32,
    ) -> BoardEnvironment {
        let memory = observer.and_then(|unit| self.memories.get(&unit.id));
        let mut known = memory.map_or(CellMask::default(), |memory| memory.known);
        known.extend(visible);
        let last_seen = memory
            .into_iter()
            .flat_map(|memory| memory.contacts.values())
            .filter(|contact| {
                !visible.contains(contact.cell)
                    && !visible_units.iter().any(|unit| unit.id == contact.unit)
            })
            .cloned()
            .collect();
        let last_seen_bombs = memory
            .into_iter()
            .flat_map(|memory| &memory.bombs)
            .filter(|bomb| bomb.turn != turn || !visible.contains(bomb.cell))
            .cloned()
            .collect();
        BoardEnvironment {
            mode: self.config.mode,
            hour: self.hour(),
            completed_turns: self.completed_turns,
            sight_radius: self.sight_radius(),
            structures: self.structures.clone(),
            control_zone: if self.config.mode == GameMode::Control {
                control_zone().to_vec()
            } else {
                Vec::new()
            },
            visible_cells: visible.iter().collect(),
            known_cells: known.iter().collect(),
            last_seen,
            last_seen_bombs,
            scores: self.scores,
            observer: observer.map(|unit| unit.id.clone()),
            active_controller,
        }
    }
}

fn control_zone() -> [Cell; 4] {
    let upper = BOARD / 2 - 1;
    let lower = BOARD / 2;
    [
        Cell::new(upper, upper),
        Cell::new(lower, upper),
        Cell::new(upper, lower),
        Cell::new(lower, lower),
    ]
}

fn generate_structures(seed: u64) -> (Vec<Vec<Cell>>, CellMask) {
    // Use a separate deterministic stream so terrain does not change initiative or combat rolls.
    let mut rng = Rng::new(seed ^ 0xE8D4_A4F2_15C3_7B1D);
    let desired = (1 + rng.next_u64() % 3) as usize;
    let center = control_zone();
    let mut structures = Vec::with_capacity(desired);
    let mut blocked = CellMask::default();
    for _ in 0..128 {
        let allowed = |cell: Cell| {
            (2..BOARD - 2).contains(&cell.y)
                && !center.contains(&cell)
                && !blocked.contains(cell)
                && !cell
                    .neighbors(BOARD)
                    .into_iter()
                    .any(|neighbor| blocked.contains(neighbor))
        };
        let origin = Cell::new(
            (rng.next_u64() % u64::from(BOARD)) as u8,
            (rng.next_u64() % u64::from(BOARD)) as u8,
        );
        if !allowed(origin) {
            continue;
        }
        let size = (3 + rng.next_u64() % 4) as usize;
        let mut structure = vec![origin];
        while structure.len() < size {
            let mut frontier: Vec<_> = structure
                .iter()
                .flat_map(|cell| cell.neighbors(BOARD))
                .filter(|cell| allowed(*cell) && !structure.contains(cell))
                .collect();
            if frontier.is_empty() {
                break;
            }
            frontier.sort_unstable();
            frontier.dedup();
            let index = (rng.next_u64() % frontier.len() as u64) as usize;
            structure.push(frontier[index]);
        }
        if structure.len() != size {
            continue;
        }
        let mut candidate = blocked;
        for &cell in &structure {
            candidate.insert(cell);
        }
        if connected(candidate) {
            blocked = candidate;
            structure.sort_unstable();
            structures.push(structure);
            if structures.len() == desired {
                return (structures, blocked);
            }
        }
    }
    // The bounded search still returns a valid board if it exhausts its attempts.
    let fallback = [
        vec![Cell::new(2, 3), Cell::new(2, 4), Cell::new(3, 3)],
        vec![Cell::new(10, 3), Cell::new(11, 3), Cell::new(11, 4)],
        vec![Cell::new(2, 9), Cell::new(2, 10), Cell::new(3, 9)],
    ];
    let structures: Vec<_> = fallback.into_iter().take(desired).collect();
    let mut blocked = CellMask::default();
    for &cell in structures.iter().flatten() {
        blocked.insert(cell);
    }
    (structures, blocked)
}

fn connected(blocked: CellMask) -> bool {
    let start = Cell::new(0, 0);
    let mut visited = CellMask::default();
    visited.insert(start);
    let mut frontier = vec![start];
    while let Some(cell) = frontier.pop() {
        for neighbor in cell.neighbors(BOARD) {
            if !blocked.contains(neighbor) && visited.insert(neighbor) {
                frontier.push(neighbor);
            }
        }
    }
    visited.count() + blocked.count() == u16::from(BOARD) * u16::from(BOARD)
}

#[cfg(test)]
mod tests {
    use fleetworks_contracts::bbk::AutopilotAvailability;
    use fleetworks_contracts::bbk::Command;
    use fleetworks_contracts::bbk::DecisionSource;
    use fleetworks_contracts::bbk::RejectionCode;
    use fleetworks_contracts::bbk::RosterEntry;
    use fleetworks_contracts::bbk::SessionStatus;
    use fleetworks_contracts::bbk::UnitKind;
    use fleetworks_contracts::bbk::RULESET_V3;

    use super::*;
    use crate::bbk::perspective;
    use crate::bbk::perspective::SessionMeta;
    use crate::bbk::rules::Actor;
    use crate::bbk::rules::GameState;
    use crate::bbk::rules::Step;

    fn match_at(mode: GameMode, initial_hour: u8) -> GameState {
        let knights = [RosterEntry::new(UnitKind::Knight, true)];
        GameState::new_with_simulation(
            &knights,
            &knights,
            6,
            SimulationConfig { mode, initial_hour },
        )
        .0
    }

    fn apply(state: &GameState, command: &Command) -> Result<Step, RejectionCode> {
        state.apply(
            &RULESET_V4,
            &Actor {
                unit: state.active_unit.as_deref().unwrap_or("P1-K1"),
                expected_revision: state.revision,
                controller_epoch: state.controller_epoch,
                source: DecisionSource::Manual,
            },
            command,
        )
    }

    #[test]
    fn seeded_structures_are_connected_separate_and_reachable() {
        for seed in 0..32 {
            let (structures, blocked) = generate_structures(seed);
            assert_eq!((structures.clone(), blocked), generate_structures(seed));
            assert!((1..=3).contains(&structures.len()));
            assert!(connected(blocked), "seed {seed}");
            let mut all = CellMask::default();
            for structure in structures {
                assert!((3..=6).contains(&structure.len()));
                let mut seen = CellMask::default();
                let mut queue = vec![structure[0]];
                seen.insert(structure[0]);
                while let Some(cell) = queue.pop() {
                    for neighbor in cell.neighbors(BOARD) {
                        if structure.contains(&neighbor) && seen.insert(neighbor) {
                            queue.push(neighbor);
                        }
                    }
                }
                assert_eq!(usize::from(seen.count()), structure.len(), "seed {seed}");
                for cell in structure {
                    assert!(all.insert(cell), "structures overlap for seed {seed}");
                    assert!((2..BOARD - 2).contains(&cell.y));
                    assert!(!control_zone().contains(&cell));
                    assert!(blocked.contains(cell));
                }
            }
        }
    }

    #[test]
    fn terrain_occludes_symmetrically_and_clips_the_corner() {
        let blockers = [Cell::new(1, 0)];
        let visible = |from: Cell, to| from.has_clear_line(to, |cell| blockers.contains(&cell));
        assert!(visible(Cell::new(0, 0), Cell::new(1, 0)));
        assert!(!visible(Cell::new(0, 0), Cell::new(2, 0)));
        assert!(!visible(Cell::new(0, 0), Cell::new(1, 1)));
        for a in board_cells() {
            for b in board_cells() {
                if !blockers.contains(&a) && !blockers.contains(&b) {
                    assert_eq!(visible(a, b), visible(b, a), "{a} -> {b}");
                }
            }
        }
    }

    #[test]
    fn clock_wraps_and_control_scores_once_per_pair() {
        let mut state = match_at(GameMode::Control, 22);
        state.units[0].cell = control_zone()[0];
        let paused = state.pause().unwrap().0;
        assert_eq!(paused.environment.as_ref().unwrap().hour(), 22);
        state = paused.resume(&[]).unwrap().0;
        let step = apply(&state, &Command::EndTurn).unwrap();
        let snapshot = step.closed.unwrap().snapshot;
        let closed = snapshot.environment.as_ref().unwrap();
        assert_eq!(
            (closed.hour(), closed.sight_radius(), closed.completed_turns),
            (0, 5, 1)
        );
        assert_eq!(closed.scores, [0; 2]);
        state = apply(&step.state, &Command::EndTurn).unwrap().state;
        assert_eq!(state.environment.as_ref().unwrap().scores, [1, 0]);

        state.units[1].cell = control_zone()[1];
        for _ in 0..2 {
            state = apply(&state, &Command::EndTurn).unwrap().state;
        }
        assert_eq!(
            state.environment.as_ref().unwrap().scores,
            [1, 0],
            "contested zone"
        );
        state.units[1].cell = Cell::new(0, 0);

        for _ in 4..60 {
            state = apply(&state, &Command::EndTurn).unwrap().state;
        }
        let env = state.environment.as_ref().unwrap();
        assert_eq!(env.completed_turns, 60);
        assert_eq!(env.scores, [29, 0]);
        assert_eq!(state.status, SessionStatus::Finished);
        assert_eq!(state.outcome, Some(Outcome::Winner { team: Team::P1 }));
        assert!(matches!(
            apply(&state, &Command::EndTurn),
            Err(RejectionCode::GameOver)
        ));
    }

    #[test]
    fn discovery_rewards_unique_traversable_cells() {
        let mut state = match_at(GameMode::Discovery, 12);
        let initial = state.environment.as_ref().unwrap().scores;
        assert!(initial.iter().all(|&count| count > 0));
        for _ in 0..12 {
            state = apply(&state, &Command::EndTurn).unwrap().state;
            assert_eq!(state.environment.as_ref().unwrap().scores, initial);
        }
    }

    #[test]
    fn an_elimination_during_an_action_closes_the_clock_once() {
        let mut state = match_at(GameMode::Classic, 12);
        state.units[0].cell = control_zone()[0];
        state.units[1].cell = control_zone()[1];
        let enemy = state.active_team.other().index();
        state.units[enemy].health = 1;
        state.units[enemy].shield = 0;
        let step = apply(
            &state,
            &Command::Attack {
                target: state.units[enemy].id.clone(),
            },
        )
        .unwrap();
        let snapshot = step.closed.unwrap().snapshot;
        let env = snapshot.environment.as_ref().unwrap();
        assert_eq!(env.completed_turns, 1);
        assert_eq!(env.hour(), 14);
        assert_eq!(step.state.status, SessionStatus::Finished);
    }

    #[test]
    fn observations_exclude_hidden_dynamic_state_and_teammate_memory() {
        let knights = [RosterEntry::new(UnitKind::Knight, true); 2];
        let mut state =
            GameState::new_with_simulation(&knights, &knights, 6, SimulationConfig::default()).0;
        let first = "P1-K1";
        let ally = "P1-K2";
        let enemy = "P2-K1";
        state.units[0].cell = Cell::new(0, 0);
        state.units[1].cell = Cell::new(10, 10);
        state.units[2].cell = Cell::new(11, 10);
        state.units[3].cell = Cell::new(13, 13);
        let env = state.environment.as_mut().unwrap();
        env.structures.clear();
        env.blocked = CellMask::default();
        env.memories.clear();
        env.refresh(&state.units, &state.bombs, state.turn);
        let ally_observation = perspective::observe(&state, ally).unwrap();
        assert!(ally_observation.units.iter().any(|unit| unit.id == enemy));
        let initial = perspective::observe(&state, first).unwrap();
        assert!(!initial.units.iter().any(|unit| unit.id == enemy));
        assert!(initial.board.last_seen.is_empty());

        let mut alternate = state.clone();
        alternate.units[2].cell = Cell::new(11, 13);
        alternate.units[2].health = 1;
        alternate.units[2].alive = false;
        alternate.rng.draws += 9;
        alternate.event_seq += 15;
        alternate.next_bomb = 12;
        alternate.bombs.push(Bomb {
            id: "BM11".to_owned(),
            team: Team::P2,
            planter: enemy.to_owned(),
            cell: Cell::new(12, 13),
            planted_turn: state.turn,
            fuse_ends_turn: state.turn + 1,
        });
        assert_eq!(perspective::observe(&alternate, first).unwrap(), initial);

        let meta = SessionMeta {
            session: "match".to_owned(),
            name: "Game".to_owned(),
            created_at: String::new(),
        };
        let viewer = state.active_team.other();
        let public = perspective::project(&state, viewer, &meta, AutopilotAvailability::ready());
        assert!(public.units.is_empty() && public.bombs.is_empty());
        assert!(
            public.autopilot_turn(),
            "the public controller supports continued simulation"
        );
        assert!(public.environment.unwrap().visible_cells.is_empty());
    }

    #[test]
    fn legacy_state_does_not_add_environment_to_serialized_replay() {
        let knights = [RosterEntry::new(UnitKind::Knight, true)];
        let state = GameState::new(&RULESET_V3, &knights, &knights, 6).0;
        let serialized = serde_json::to_string(&state).unwrap();
        assert!(!serialized.contains("environment"));
        let replay: GameState = serde_json::from_str(&serialized).unwrap();
        assert_eq!(replay.canonical_hash(), state.canonical_hash());
    }
}
