"""Policy inputs derived from BBK's unit-local simulator observations."""

import math
from dataclasses import dataclass
from enum import IntEnum
from typing import NamedTuple

import torch


BOARD_SIZE = 14
BOARD_AREA = BOARD_SIZE * BOARD_SIZE
BOARD_CHANNELS = 12
MAX_ENTITIES = 12  # Actor, objective, and the other units or their contacts.
MAX_ACTIONS = 12
MAX_NODES = MAX_ENTITIES + MAX_ACTIONS
UNIT_KINDS = ("knight", "bomber", "banner")
ACTION_KINDS = ("move", "attack", "plant_bomb", "throw_bomb", "field_on", "field_off", "end_turn")


class NodeKind(IntEnum):
    ACTOR = 0
    OBSERVED_UNIT = 1
    CONTACT = 2
    OBJECTIVE = 3
    ACTION = 4


class Relation(IntEnum):
    NONE = 0
    ACTOR = 1
    OBSERVED = 2
    REMEMBERED = 3
    OBJECTIVE = 4
    NEARBY = 5
    TARGET = 6


@dataclass
class Features:
    cell: tuple[int, int]
    kind: NodeKind
    unit_kind: str | None = None
    side: int = 0
    health: int = 0
    shield: int = 0
    ap: int = 0
    free_steps: int = 0
    attacks: int = 0
    field_active: bool = False
    field_radius: int = 0
    ready_ghosts: int = 0
    frightened: bool = False
    age: int = 0
    action_kind: str | None = None
    ap_cost: int = 0
    route_steps: int | None = None
    route_gain: int = 0
    objective_mode: int = 0
    hour: int = 0
    sight_radius: int = 0
    score_delta: int = 0

    def encode(self, origin):
        x, y = self.cell
        phase = math.tau * self.hour / 24
        return [
            *(self.kind == kind for kind in NodeKind),
            *(self.unit_kind == kind for kind in UNIT_KINDS),
            *(self.action_kind == kind for kind in ACTION_KINDS),
            self.side,
            (x - origin[0]) / (BOARD_SIZE - 1),
            (y - origin[1]) / (BOARD_SIZE - 1),
            self.health / 10,
            self.shield / 5,
            self.ap / 5,
            self.free_steps / 5,
            self.attacks / 5,
            self.field_active,
            self.field_radius / BOARD_SIZE,
            self.ready_ghosts / 5,
            self.frightened,
            min(self.age, 24) / 24,
            self.ap_cost / 5,
            self.route_steps is not None,
            math.log1p(self.route_steps or 0) / math.log1p(BOARD_AREA),
            max(-4, min(4, self.route_gain)) / 4,
            self.objective_mode,
            math.sin(phase),
            math.cos(phase),
            self.sight_radius / BOARD_SIZE,
            self.score_delta / (BOARD_AREA if self.objective_mode == -1 else 20),
        ]


NODE_FEATURES = len(Features((0, 0), NodeKind.ACTOR).encode((0, 0)))


class Frame(NamedTuple):
    board: torch.Tensor
    nodes: torch.Tensor
    cells: torch.Tensor
    relations: torch.Tensor
    legal: torch.Tensor


def cell_index(cell):
    x, y = cell
    return y * BOARD_SIZE + x


def distance(first, second):
    return abs(first[0] - second[0]) + abs(first[1] - second[1])


def side(unit, actor):
    return 1 if unit["team"] == actor["team"] else -1


def unit_features(unit, actor, kind):
    field = unit.get("field", {})
    return Features(
        cell=tuple(unit["cell"]),
        kind=kind,
        unit_kind=unit["kind"],
        side=side(unit, actor),
        health=unit["health"],
        shield=unit["shield"],
        ap=unit["ap"],
        free_steps=unit["free_steps"],
        attacks=unit.get("attacks", 0),
        field_active=field.get("active", False),
        field_radius=field.get("radius", 0),
        ready_ghosts=sum(ghost["ready"] for ghost in field.get("ghosts", [])),
        frightened=unit["fright"] in ("active", "active_and_pending"),
    )


def board_tensor(view, visible, contacts):
    actor, board = view["unit"], view["board"]
    planes = [[0] * BOARD_AREA for _ in range(BOARD_CHANNELS)]
    maps = (
        board["visible_cells"],
        board["known_cells"],
        (cell for structure in board["structures"] for cell in structure),
        board["control_zone"],
        (actor["cell"],),
        (unit["cell"] for unit in visible if side(unit, actor) > 0),
        (unit["cell"] for unit in visible if side(unit, actor) < 0),
        (unit["cell"] for unit in contacts if side(unit, actor) > 0),
        (unit["cell"] for unit in contacts if side(unit, actor) < 0),
        (item["cell"] for item in view["bombs"]),
        (item["cell"] for item in board.get("last_seen_bombs", [])),
        (unit["cell"] for unit in [actor, *visible] if unit.get("field", {}).get("active")),
    )
    for plane, cells in zip(planes, maps):
        for cell in cells:
            plane[cell_index(cell)] = 1
    return torch.tensor(planes, dtype=torch.uint8).view(BOARD_CHANNELS, BOARD_SIZE, BOARD_SIZE)


def build_frame(decision):
    view, actions = decision["observation"], decision["actions"]
    if view["ruleset"] != 4 or not 1 <= len(actions) <= MAX_ACTIONS:
        raise ValueError("expected a V4 BBK observation and a bounded action shortlist")
    actor, board = view["unit"], view["board"]
    origin = tuple(actor["cell"])
    visible = [unit for unit in view["units"] if unit["id"] != actor["id"] and unit["alive"]]
    seen = {unit["id"] for unit in visible} | {actor["id"]}
    contacts = [unit for unit in board["last_seen"] if unit["unit"] not in seen]
    # Preserve the Classic and Control values used by existing checkpoints.
    objective_mode = {"classic": 0, "control": 1, "discovery": -1}[board["mode"]]
    objective_cell = min(
        map(tuple, board["control_zone"]) if objective_mode == 1 else (),
        key=lambda cell: (distance(origin, cell), cell),
        default=origin,
    )
    team_index = {"P1": 0, "P2": 1}[actor["team"]]
    scores = board["scores"]
    entities = [
        unit_features(actor, actor, NodeKind.ACTOR),
        Features(
            objective_cell,
            NodeKind.OBJECTIVE,
            objective_mode=objective_mode,
            hour=board["hour"],
            score_delta=scores[team_index] - scores[1 - team_index],
            sight_radius=board["sight_radius"],
        ),
    ]
    entities.extend(unit_features(unit, actor, NodeKind.OBSERVED_UNIT) for unit in visible)
    entities.extend(
        Features(
            tuple(unit["cell"]),
            NodeKind.CONTACT,
            unit_kind=unit["kind"],
            side=side(unit, actor),
            age=max(0, board["completed_turns"] - unit["turn"]),
        )
        for unit in contacts
    )
    if len(entities) > MAX_ENTITIES:
        raise ValueError("unit observation exceeds the BBK graph entity budget")

    relations = [[Relation.NONE] * MAX_NODES for _ in range(MAX_NODES)]
    # Rows receive messages; columns supply messages.
    relations[0][1] = Relation.OBJECTIVE
    relations[1][0] = Relation.ACTOR
    for index, entity in enumerate(entities[2:], start=2):
        relations[0][index] = (
            Relation.OBSERVED if entity.kind == NodeKind.OBSERVED_UNIT else Relation.REMEMBERED
        )
        relations[index][0] = Relation.ACTOR
        for other in range(2, index):
            if distance(entity.cell, entities[other].cell) <= 3:
                relations[other][index] = relations[index][other] = Relation.NEARBY

    node_values = [[0] * NODE_FEATURES for _ in range(MAX_NODES)]
    cells = [0] * MAX_NODES
    for index, entity in enumerate(entities):
        node_values[index] = entity.encode(origin)
        cells[index] = cell_index(entity.cell)

    target_nodes = {unit["id"]: index for index, unit in enumerate(visible, start=2)}
    actor_route = decision.get("actor_route_steps")
    for index, action in enumerate(actions, start=MAX_ENTITIES):
        cell = action["cell"]["x"], action["cell"]["y"]
        route = action.get("route_steps")
        route_gain = actor_route - route if route is not None and actor_route is not None else 0
        feature = Features(
            cell,
            NodeKind.ACTION,
            action_kind=action["kind"],
            ap_cost=action["ap_cost"],
            route_steps=route,
            route_gain=route_gain,
        )
        node_values[index] = feature.encode(origin)
        cells[index] = cell_index(cell)
        relations[index][0] = Relation.ACTOR
        relations[index][1] = Relation.OBJECTIVE
        for other, entity in enumerate(entities[2:], start=2):
            if distance(cell, entity.cell) <= 3:
                relations[index][other] = (
                    Relation.NEARBY if entity.kind == NodeKind.OBSERVED_UNIT else Relation.REMEMBERED
                )
        target = action.get("target")
        if target is not None:
            relations[index][target_nodes[target]] = Relation.TARGET

    return Frame(
        board_tensor(view, visible, contacts),
        torch.tensor(node_values, dtype=torch.float32),
        torch.tensor(cells, dtype=torch.long),
        torch.tensor(relations, dtype=torch.uint8),
        torch.arange(MAX_ACTIONS) < len(actions),
    )
