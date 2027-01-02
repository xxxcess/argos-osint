"""Bounds checks for the scripted Rune guided lessons."""

import math


SCRIPT_DIR = "apps/fleetworks-desktop/tests/fixtures/scripts"
LESSON_NAV = ("studio-lesson-back", "studio-lesson-next")
# Each entry names the presses in order and the active buttons the resulting
# lesson must fully display. Other controls may scroll offscreen in that lesson.
GUIDED_ACTIONS = {
    ("analysis-exploration-numeric", "guided-histogram.json"): (
        ("studio-lesson-next",), LESSON_NAV,
    ),
    ("analysis-exploration-numeric", "guided-pairs.json"): (
        ("studio-lesson-next", "studio-lesson-next"), LESSON_NAV,
    ),
    ("analysis-exploration-numeric", "guided-source-map.json"): (
        ("studio-profile-map",), ("studio-lesson-back", "studio-profile-map"),
    ),
    ("analysis-exploration-publish", "guided-questions.json"): (
        ("analysis-studio-discovery", "analysis-studio-questions"),
        ("analysis-question-fields", "analysis-question-table",
         "analysis-question-verify", "analysis-studio-result"),
    ),
    ("analysis-exploration-publish", "guided-lenses.json"): (
        ("analysis-studio-discovery", "analysis-studio-questions", "analysis-studio-next-lens"),
        ("analysis-studio-lens-spectrum", "analysis-studio-lens-sentinel",
         "analysis-studio-lens-ensemble", "analysis-studio-lens-back"),
    ),
    ("analysis-exploration-publish", "guided-inspector.json"): (
        ("analysis-studio-discovery", "analysis-studio-open-evidence"),
        ("analysis-studio-evidence-back", "analysis-studio-source-examples"),
    ),
    ("inbox-qa-measurement", "guided-explanation.json"): (
        ("inbox-qa-guide-toggle",), ("inbox-qa-guide-toggle",),
    ),
}


def guided_actions(case):
    script = case.get("script") or ""
    prefix = SCRIPT_DIR + "/"
    if script.startswith(prefix):
        return GUIDED_ACTIONS.get((case.get("scene"), script.removeprefix(prefix)))
    return None


def rectangle(values):
    if (not isinstance(values, list) or len(values) != 4
            or any(type(value) not in (float, int) or not math.isfinite(value) for value in values)
            or min(values[2:]) <= 0):
        raise ValueError("invalid rectangle")
    x, y, width, height = values
    return x, y, x + width, y + height


def fits(bounds, clip):
    left, top, right, bottom = rectangle(bounds)
    clip_left, clip_top, clip_right, clip_bottom = rectangle(clip)
    # The accessibility dump rounds geometry to tenths of a point.
    tolerance = 0.1
    return (clip_left - tolerance <= left and right <= clip_right + tolerance
            and clip_top - tolerance <= top and bottom <= clip_bottom + tolerance)


def validate_final_actions(tree, viewport, required):
    buttons = set()
    pending = [(tree, ())]
    while pending:
        node, clips = pending.pop()
        key = node.get("key")
        if key in required:
            if (key in buttons or node.get("role") != "button" or "disabled" in node.get("states", ())
                    or "click" not in node.get("actions", ()) or not node.get("name", "").strip()):
                raise ValueError(f"{key} is not a unique, named and enabled button")
            bounds = node.get("bounds")
            if not all(fits(bounds, clip) for clip in (viewport, *clips)):
                raise ValueError(f"{key} is clipped in the final capture (bounds {bounds})")
            buttons.add(key)
        if "clips" in node.get("states", ()):
            clips = (*clips, node.get("bounds"))
        pending.extend((child, clips) for child in node.get("children", ()))
    for key in required:
        if key not in buttons:
            raise ValueError(f"{key} is missing in the final accessibility tree")


def validate_presses(frames, viewport, expected):
    # Rune emits path metadata once and only records changed element geometry.
    # The press may replace its button, so use the preceding rendered frame.
    paths, rendered = {}, {}
    pressed = []
    for frame in frames:
        for event in frame.get("ev", ()):
            if not event.startswith("press "):
                continue
            path = event.removeprefix("press ")
            key = path.rsplit("/", 1)[-1]
            row = rendered.get(paths.get(path))
            if row is None or len(row) not in (8, 12):
                raise ValueError(f"{key} has no rendered bounds before press")
            bounds = row[1:5]
            # Rune appends visible bounds when a render clip cuts the element.
            if not fits(bounds, viewport) or (len(row) == 12 and not fits(bounds, row[8:12])):
                raise ValueError(f"{key} is clipped before press at {frame.get('t')} ms (bounds {bounds})")
            pressed.append(key)
        paths.update((entry["nm"], entry["id"]) for entry in frame.get("m", ()))
        rendered.update((row[0], row) for row in frame.get("e", ()))
        for element_id in frame.get("g", ()):
            rendered.pop(element_id, None)
    if tuple(pressed) != expected:
        raise ValueError(f"expected presses {expected}, recorded {tuple(pressed)}")
