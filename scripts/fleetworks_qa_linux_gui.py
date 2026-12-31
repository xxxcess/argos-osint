#!/usr/bin/env python3
"""Verify offline startup and Inbox streaming in the packaged Linux window."""

import argparse
import contextlib
import io
import json
import os
from pathlib import Path
import re
import secrets
import shlex
import signal
import socket
import subprocess
import sys
import tempfile
import time

from fleetworks_local_backend_smoke import check_zero_bound_sockets, resolve_companion_binary
from fleetworks_qa_pack import install_gated_fixture
from fleetworks_qa_smoke import (
    DEFAULT_INFERENCE_PROFILE,
    FIXTURE_MODEL_MEMORY_MIB,
    NOTIFICATION_QUESTION,
    bundled_inbox_worker,
    host_utilization_text,
    report_diagnostics,
)

MAX_STAGE_DIAGNOSTIC_BYTES = 256 * 1024

GATEWAY_QUESTION = "Is the gateway ready?"
MEMORY_QUESTION = "What is the current memory usage?"
TRACE_QUESTION = NOTIFICATION_QUESTION
SOURCES_TOGGLE = "inbox-qa-sources-toggle"
SOURCES_CONTENT = "inbox-qa-sources"
SOURCES_BACK = "inbox-qa-sources-back"
TRACE_TOGGLE = "inbox-qa-trace-toggle"
TRACE_CONTENT = "inbox-qa-trace"
TRACE_BACK = "inbox-qa-trace-back"
CONTEXT_METER = "inbox-qa-context"
RESPONSE_TIME = "inbox-qa-response-time"
TRANSCRIPT_TOGGLE = "inbox-qa-transcript-toggle"
COLLAPSED_TRANSCRIPT = "inbox-qa-transcript-collapsed"
PREVIOUS_EXCHANGE = "inbox-qa-history-previous"
NEXT_EXCHANGE = "inbox-qa-history-next"
DRAWER = "inbox-layer"
COMPOSER = "inbox-qa-composer"
COMPOSER_LABEL = "Question for the Inbox assistant"
INBOX_TOOLBAR = "inbox-toggle"
INBOX_DISMISS = "inbox-toggle-close"
TERMINAL = {"answered", "insufficient_context", "failed", "canceled"}
BUNDLED_ACTOR_ROWS = 94_987
VISIBLE_CANCEL_LIMIT_MS = 2000


def require(condition, description):
    if not condition:
        raise AssertionError(description)


def wait_for(probe, app, description, timeout=90, *, interval=0.1, retry_stale_node=False):
    from gi.repository import GLib

    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if app.poll() is not None:
            raise RuntimeError(f"Fleetworks exited at {description} with status {app.returncode}")
        try:
            value = probe()
        except GLib.Error as error:
            # Transitions can unregister a subtree between enumerating a node and
            # looking at its children. The next probe reacquires the live tree.
            missing_tree = (error.domain, error.code, error.message) == (
                "atspi_error", 0, "The application no longer exists"
            )
            stale_node = (
                retry_stale_node
                and error.domain == "atspi_error"
                and error.code == 1
                and re.fullmatch(r"/org/a11y/atspi/accessible/[0-9]+/[0-9]+", error.message)
            )
            if not (missing_tree or stale_node):
                raise
            if app.poll() is not None:
                raise RuntimeError(f"Fleetworks exited at {description} with status {app.returncode}") from error
            value = None
        if value is not None:
            return value
        time.sleep(interval)
    if app.poll() is not None:
        raise RuntimeError(f"Fleetworks exited at {description} with status {app.returncode}")
    raise TimeoutError(f"Fleetworks window did not reach {description}")


def measure_visible_cancellation(position, canceled_view, app):
    x, y, width, height = position
    subprocess.run(["xdotool", "mousemove", str(x + width // 2), str(y + height // 2)],
                   check=True, timeout=5)
    started = time.monotonic_ns()
    limit_ns = VISIBLE_CANCEL_LIMIT_MS * 1_000_000
    try:
        subprocess.run(["xdotool", "click", "--delay", "0", "1"], check=True,
                       timeout=VISIBLE_CANCEL_LIMIT_MS / 1000)
        remaining_ns = limit_ns - (time.monotonic_ns() - started)
        wait_for(canceled_view, app, "the visible Sources panel with Stop removed",
                 timeout=max(0, remaining_ns) / 1_000_000_000, interval=0.03, retry_stale_node=True)
    except (TimeoutError, subprocess.TimeoutExpired) as error:
        raise AssertionError(f"Visible cancellation was not observed within {VISIBLE_CANCEL_LIMIT_MS} ms") from error
    elapsed_ns = time.monotonic_ns() - started
    elapsed_ms = elapsed_ns / 1_000_000
    require(elapsed_ns <= limit_ns,
            f"Visible cancellation took {elapsed_ms:.6f} ms, exceeding {VISIBLE_CANCEL_LIMIT_MS} ms")
    return round(elapsed_ms, 1)


def descendants(root):
    yield root
    for child in root:
        if child is not None:
            yield from descendants(child)



def companion_proxy(home, app, pack_override=None, *, legacy=False):
    proxy = home / "argos-api-host"
    journal = home / "qa-ipc-journal.jsonl"
    companion_stderr = home / "qa-companion-stderr.log"
    observer = Path(__file__).resolve().with_name("fleetworks_qa_ipc_observer.py")
    # The real launcher strips ambient settings before starting the fixture proxy.
    command = ["/usr/bin/env", f"FLEETWORKS_QA_MEMORY_MIB={FIXTURE_MODEL_MEMORY_MIB}"]
    if pack_override is not None:
        command += [f"FLEETWORKS_QA_PACK_ROOT={pack_override['root']}",
                    f"FLEETWORKS_QA_MANIFEST_SHA256={pack_override['manifest_sha256']}"]
    command += [
        "/usr/bin/python3", "-B", str(observer),
        "--stderr-log", str(companion_stderr),
    ]
    if legacy:
        command.append("--legacy-inbox")
    command += [str(resolve_companion_binary(app=app)), str(journal)]
    proxy.write_text("#!/bin/sh\nexec " + shlex.join(command) + ' "$@"\n')
    proxy.chmod(0o700)
    return proxy, journal, companion_stderr


def journal_reader(journal):
    """Reuse decoded rows only while the complete prefix matches this window's journal."""
    prefix = ""
    rows = []

    def read_journal():
        nonlocal prefix, rows
        text = journal.read_text()
        # The observer appends one JSON line at a time. Ignore any unfinished write.
        complete = text[:text.rfind("\n") + 1]
        if not complete.startswith(prefix):
            prefix, rows = "", []
        if len(complete) > len(prefix):
            lines = complete[len(prefix):].splitlines(keepends=True)
            added = [json.loads(line) for line in lines if line.endswith("\n")]
            rows.extend(added)
            prefix = complete
        # Consumers inspect rows without modifying them. Keep prior snapshots stable.
        return rows.copy()

    return read_journal


def screen_bounds(node, atspi):
    if node is None or not node.getState().contains(atspi.STATE_SHOWING):
        return None
    x, y, width, height = node.queryComponent().getExtents(atspi.DESKTOP_COORDS)
    if width <= 0 or height <= 0 or x < 0 or y < 0:
        return None
    return x, y, width, height


def app_roots(app, registry):
    return (node for node in registry.getDesktop(0) if node is not None and node.get_process_id() == app.pid)


def query_text(node):
    try:
        return node.queryText()
    except NotImplementedError:
        # AccessKit exports the AT-SPI Text interface only when text runs exist.
        return None


def read_x11_clipboard():
    try:
        result = subprocess.run(["xclip", "-selection", "clipboard", "-out"], stdout=subprocess.PIPE,
                                stderr=subprocess.DEVNULL, check=False, timeout=1)
        return result.stdout if result.returncode == 0 else None
    except subprocess.TimeoutExpired:
        return None


def retain_focus_diagnostics(app, registry, atspi, output, error):
    from gi.repository import GLib

    evidence = {"failure": str(error)[:240], "app_pid": app.pid, "nodes": []}
    try:
        focus = subprocess.check_output(["xdotool", "getwindowfocus"], text=True, timeout=3).strip()
        evidence["x11_focused_window"] = focus if focus.isdecimal() else None
    except (OSError, subprocess.SubprocessError):
        evidence["x11_focused_window"] = None

    states = {"focused": atspi.STATE_FOCUSED, "focusable": atspi.STATE_FOCUSABLE,
              "editable": atspi.STATE_EDITABLE, "enabled": atspi.STATE_ENABLED,
              "showing": atspi.STATE_SHOWING}
    try:
        pending = [(node, 0) for node in app_roots(app, registry)]
        for _ in range(96):
            if not pending:
                break
            node, depth = pending.pop()
            try:
                state = node.getState()
                if state.contains(atspi.STATE_DEFUNCT):
                    continue
                pending.extend((child, depth + 1) for child in reversed(list(node)) if child is not None)
                flags = {name: state.contains(value) for name, value in states.items()}
                row = {"depth": depth, "id": (node.get_accessible_id() or "")[:96], "role": node.getRoleName(),
                       "name": (node.name or "")[:120], "states": flags, "bounds": screen_bounds(node, atspi)}
                if row["id"] == CONTEXT_METER:
                    row["description"] = (node.description or "")[:120]
                if flags["editable"] and (flags["focused"] or row["name"] == COMPOSER_LABEL):
                    edit = query_text(node)
                    row["text_interface"] = edit is not None
                    if edit is not None:
                        row["text_characters"] = edit.characterCount
                        row["text"] = edit.getText(0, min(row["text_characters"], 256))
                evidence["nodes"].append(row)
            except (GLib.Error, NotImplementedError):
                continue
        evidence["truncated"] = bool(pending)
    except GLib.Error:
        evidence["tree_unavailable"] = True
    (output / "failed-accessibility.json").write_text(json.dumps(evidence, indent=2) + "\n")


def read_tail_text(path, *, max_bytes=MAX_STAGE_DIAGNOSTIC_BYTES):
    if path is None or not path.is_file():
        return ""
    with path.open("rb") as source:
        source.seek(0, os.SEEK_END)
        size = source.tell()
        if size > max_bytes:
            source.seek(size - max_bytes)
            data = source.read(max_bytes)
            _, sep, rest = data.partition(b"\n")
            if sep:
                data = rest
        else:
            source.seek(0)
            data = source.read()
    return data.decode("utf-8", errors="replace")


def extract_sanitized_stages(logs):
    captured = io.StringIO()
    with contextlib.redirect_stderr(captured):
        report_diagnostics(logs)
    return json.loads(captured.getvalue())


def retain_stage_diagnostics(stderr_paths, output, *, max_bytes=MAX_STAGE_DIAGNOSTIC_BYTES):
    chunks = [read_tail_text(path, max_bytes=max_bytes) for path in stderr_paths]
    combined = "\n".join(chunk for chunk in chunks if chunk)
    summary = extract_sanitized_stages(combined)
    (output / "failed-qa-stages.json").write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(summary), file=sys.stderr, flush=True)
    return summary


def release_gate(companion, worker, *, initial_thinking=None):
    """Release Writing or pre-arm a gate while the worker's signal is blocked."""
    # Look up the exact pack binary and direct companion parent before signaling
    # its Linux pidfd. The start time distinguishes two workers that reused a PID.
    matches = []
    for process in Path("/proc").iterdir():
        if not process.name.isdigit():
            continue
        try:
            fd = os.pidfd_open(int(process.name))
        except OSError:
            continue
        try:
            fields = (process / "stat").read_text().rpartition(") ")[2].split()
            parent = int(fields[1])
            if parent == companion and (process / "exe").readlink() == worker:
                identity = (int(process.name), int(fields[19]))
                matches.append((os.dup(fd), identity, process))
        except (OSError, IndexError, ValueError):
            continue
        finally:
            os.close(fd)
    try:
        if initial_thinking is not None and not matches:
            return None
        require(len(matches) == 1, f"expected one live isolated gated worker, found {len(matches)}")
        fd, identity, process = matches[0]
        pid, started_at = identity
        if initial_thinking is not None:
            if identity in initial_thinking:
                return None
            try:
                blocked = next((line.split()[1] for line in (process / "status").read_text().splitlines()
                                if line.startswith("SigBlk:")), "0")
                if not int(blocked, 16) & (1 << (signal.SIGUSR1 - 1)):
                    return None
            except (OSError, ValueError, IndexError):
                return None
        check_zero_bound_sockets(companion)
        check_zero_bound_sockets(pid)
        try:
            signal.pidfd_send_signal(fd, signal.SIGUSR1)
        except ProcessLookupError:
            if initial_thinking is None:
                raise
            return None
        if initial_thinking is not None:
            initial_thinking.add(identity)
            print(f"Released the isolated worker's initial Thinking gate (PID {pid}, start ticks {started_at})",
                  file=sys.stderr, flush=True)
        return identity
    finally:
        for fd, _, _ in matches:
            os.close(fd)


def event_pages(records, turn_id):
    return [row for row in records if row.get("op") == "qa_events" and row.get("turn_id") == turn_id]


def settled_turn(pages, first, expected_state, *, timing=""):
    require(pages and all(not row["gap"] for row in pages), "fixture IPC event stream contained a cursor gap")
    final = pages[-1]
    require(final["state"] == expected_state,
            f"same IPC turn expected {expected_state}, got {final['state']} at cursor {final['cursor']}{timing}")
    events = {}
    for page in pages:
        for event in page["events"]:
            prior = events.setdefault(event["sequence"], event)
            require(event == prior, "IPC replay changed an already delivered event")
    sequence = sorted(events)
    require(sequence == list(range(1, final["cursor"] + 1)), "IPC events were not consecutive")
    ordered = [events[position] for position in sequence]
    terminal = [event for event in ordered if event["state"] in TERMINAL]
    require(len(terminal) == 1 and terminal[0]["sequence"] == final["cursor"]
            and terminal[0]["state"] == expected_state,
            "expected exactly one IPC terminal event")
    findings = [event["finding"] for event in ordered if event["finding"] is not None]
    require(findings == final["findings"] and len(set(findings)) == len(findings),
            "final exchange contains duplicate or missing findings")
    require(findings[:1] == first["findings"], "final exchange replaced its early finding")
    return {**final, "terminal_events": len(terminal)}


def gateway_step(available, direction):
    """Follow the current layout, reversing at a boundary if checks reordered."""
    if "readiness-trigger-gateway" in available:
        return "readiness-trigger-gateway"
    for side in (direction, "previous" if direction == "next" else "next"):
        key = f"workstation-health-{side}"
        if key in available:
            return key
    return None


def test_window(app, registry, atspi, worker, digests, journal, output, *, legacy):
    read_journal = journal_reader(journal)
    button_roles = (atspi.ROLE_PUSH_BUTTON, atspi.ROLE_TOGGLE_BUTTON)

    def find(key, *, button=False, label=None):
        # Match the process we launched, even if another application is registered.
        for window in app_roots(app, registry):
            for node in descendants(window):
                if (key is not None and node.get_accessible_id() != key
                        or label is not None and node.name != label):
                    continue
                state = node.getState()
                if state.contains(atspi.STATE_DEFUNCT):
                    continue
                if button and (node.getRole() not in button_roles or not state.contains(atspi.STATE_ENABLED)):
                    continue
                return node
        return None

    def find_many(keys, buttons, *, within=None):
        # The streaming assertion needs several nodes from the same live frame.
        found = {}
        roots = (within,) if within is not None else app_roots(app, registry)
        for window in roots:
            for node in descendants(window):
                key = node.get_accessible_id()
                if key not in keys or key in found:
                    continue
                state = node.getState()
                if state.contains(atspi.STATE_DEFUNCT):
                    continue
                if key in buttons and (node.getRole() not in button_roles
                                       or not state.contains(atspi.STATE_ENABLED)):
                    continue
                found[key] = node
                if len(found) == len(keys):
                    return found
        return found

    def button(key, label=None, *, timeout=90):
        def activate():
            node = find(key, label=label, button=True)
            if node is None:
                return None
            if not node.queryAction().doAction(0):
                raise RuntimeError(f"Fleetworks could not activate {key}")
            return True

        wait_for(activate, app, key, timeout=timeout)

    def find_citation(turn_id, index):
        return find(f"chat-citation-{turn_id}-{index}")

    def message_time(message):
        node = find(f"chat-message-inbox-qa-{message}-time")
        if screen_bounds(node, atspi) is not None and re.fullmatch(r"(?:[1-9]|1[0-2]):[0-5]\d [AP]M", node.name or ""):
            return node
        return None

    def sources_ready(turn_id, *, expanded, nodes=None):
        citation_key = f"chat-citation-{turn_id}-0"
        if nodes is None:
            nodes = find_many({SOURCES_CONTENT, SOURCES_BACK, SOURCES_TOGGLE, citation_key},
                              {SOURCES_BACK, SOURCES_TOGGLE})
        sources = nodes.get(SOURCES_CONTENT)
        citation = nodes.get(citation_key)
        back = nodes.get(SOURCES_BACK)
        toggle = nodes.get(SOURCES_TOGGLE)
        if expanded:
            # The full-width panel replaces the reply, including its Sources trigger.
            if toggle is not None or any(screen_bounds(node, atspi) is None for node in (sources, back, citation)):
                return None
            return citation
        # Back restores the trigger while the outgoing panel can still be present in AT-SPI.
        if screen_bounds(toggle, atspi) is None or any(node is not None for node in (sources, citation, back)):
            return None
        return toggle

    def citation_details(citation):
        return tuple(node.name for node in descendants(citation)
                     if node is not citation and node.childCount == 0 and node.name)

    def focused_button(key, label=None):
        node = find(key, label=label, button=True)
        if screen_bounds(node, atspi) is not None and node.getState().contains(atspi.STATE_FOCUSED):
            return node
        return None

    wait_for(lambda: screen_bounds(find("startup-local", button=True), atspi),
             app, "visible Embedded folder chooser")
    # Bare Xvfb has no window manager to grant focus. Workstation Status refreshes
    # its checks only while the window is focused.
    windows = subprocess.check_output(
        ["xdotool", "search", "--onlyvisible", "--name", "^Fleetworks$"], text=True, timeout=5,
    ).split()
    require(len(windows) == 1, "expected one visible Fleetworks window on the fixture display")
    subprocess.run(["xdotool", "windowfocus", "--sync", windows[0]], check=True, timeout=5)
    button("startup-local")
    wait_for(lambda: focused_button("startup-start-embedded", "Start Embedded"),
             app, "explicit Embedded start after selecting a folder")
    require(not journal.is_file() or not any(
        "companion_pid" in row for row in read_journal()
    ), "selecting an Embedded folder started its companion")
    button("startup-start-embedded", "Start Embedded")

    enter_key = "startup-enter-workstation"

    def workstation_status():
        screen = find("screen-workstation")
        return screen if screen_bounds(screen, atspi) is not None else None

    def embedded_checks_ready():
        stage_key = "startup-stage-embedded-health"
        checklist_key = "startup-wiring-health-checklist"
        gateway_key = "startup-wiring-health-check-gateway"
        keys = {stage_key, checklist_key, gateway_key, enter_key}
        require(workstation_status() is None, "Workstation opened before Enter Workstation was pressed")
        nodes = find_many(keys, {enter_key})
        if any(screen_bounds(nodes.get(key), atspi) is None for key in keys):
            return None
        if (nodes[gateway_key].name in ("Gateway: Passed", "Gateway: Unavailable")
                and nodes[enter_key].name == "Enter Workstation"):
            return nodes[stage_key]
        return None

    def bundled_actor_ready():
        wizard = find("actor-seed-wizard-dialog")
        rows = find("maintenance-dataset-validated", label=f"Bundled CSV · {BUNDLED_ACTOR_ROWS:,} rows validated")
        seed = find("maintenance-confirm", button=True)
        if any(screen_bounds(node, atspi) is None for node in (wizard, rows, seed)):
            return None
        return True

    def require_no_seed():
        require(not any(row.get("op") == "seed_actors" for row in read_journal()),
                "the app accepted an actor seed without operator confirmation")

    wait_for(embedded_checks_ready, app, "Embedded health checks ready to enter")
    # Observe the checklist beyond the former two-second automatic handoff.
    time.sleep(2.25)
    health_stage = wait_for(embedded_checks_ready, app, "retained Embedded health checklist", timeout=3)
    buttons = [node.get_accessible_id() for node in descendants(health_stage)
               if node.getRole() == atspi.ROLE_PUSH_BUTTON and screen_bounds(node, atspi) is not None]
    require(buttons == [enter_key], f"Unexpected Embedded health controls: {buttons}")
    require_no_seed()
    subprocess.run(["scrot", "--overwrite", str(output / "startup-embedded-health.png")],
                   check=True, timeout=5)
    button(enter_key, "Enter Workstation", timeout=4)
    wait_for(workstation_status, app, "Workstation Status after Enter Workstation", timeout=8)
    require_no_seed()
    require(find("workstation-build-actor-index", button=True) is None,
            "the index build was available before a catalog was seeded")
    subprocess.run(["scrot", "--overwrite", str(output / "startup-workstation-status.png")],
                   check=True, timeout=5)
    actors = wait_for(lambda: screen_bounds(find("nav-actors"), atspi), app,
                      "Actors in Library", timeout=10, retry_stale_node=True)
    x, y, width, height = actors
    subprocess.run(["xdotool", "mousemove", str(x + width // 2), str(y + height // 2),
                    "click", "1"], check=True, timeout=5)
    button("actors-seed", "Seed actors")
    button("maintenance-bundled-csv")
    wait_for(bundled_actor_ready, app, "validated actor CSV from Actors", timeout=180)
    require_no_seed()
    subprocess.run(["scrot", "--overwrite", str(output / "workstation-actor-seed-confirmation.png")],
                   check=True, timeout=5)
    button("maintenance-cancel")
    wait_for(lambda: find("actor-search") if find("actor-seed-wizard-dialog") is None else None,
             app, "Actors after cancelling the actor CSV wizard", timeout=4)
    button("open-workstation-settings", "Settings")

    def settings_window():
        result = subprocess.run(
            ["xdotool", "search", "--onlyvisible", "--name", "^Fleetworks Settings$"],
            text=True, capture_output=True, check=False, timeout=5,
        )
        return result.stdout.strip() or None

    settings_id = wait_for(settings_window, app, "secondary Settings window", timeout=10)
    subprocess.run(["xdotool", "windowfocus", "--sync", settings_id], check=True, timeout=5)

    def workstation_tab():
        tabs = find("settings-toolbar-tabs")
        if tabs is not None:
            return next((node for node in descendants(tabs)
                         if node.name == "Workstation" and node.getRole() == atspi.ROLE_RADIO_BUTTON), None)
        return None

    tab = wait_for(workstation_tab, app, "Workstation tab in Settings", retry_stale_node=True)
    require(tab.queryAction().doAction(0), "Could not select Workstation settings")
    toggle_key = "settings-secondary-assistant-toggle"

    def enable_assistant():
        control = find(toggle_key, label="Assistant")
        if control is None or control.getRole() != atspi.ROLE_TOGGLE_BUTTON:
            return None
        state = control.getState()
        if not state.contains(atspi.STATE_ENABLED):
            return None
        require(not state.contains(atspi.STATE_PRESSED), "Assistant must start off")
        require(control.queryAction().doAction(0), "Fleetworks could not enable Assistant")
        return True

    wait_for(enable_assistant, app, "Assistant switch in Workstation settings")

    def assistant_enabled():
        control = find(toggle_key, label="Assistant")
        if control is not None and control.getState().contains(atspi.STATE_PRESSED):
            return True
        return None

    wait_for(assistant_enabled, app, "Assistant enabled", retry_stale_node=True)
    button("settings-readiness-open", "Open readiness")
    wait_for(lambda: True if settings_window() is None else None, app, "Settings dismissed", timeout=8)
    subprocess.run(["xdotool", "windowfocus", "--sync", windows[0]], check=True, timeout=5)
    wait_for(workstation_status, app, "Today after closing Settings", timeout=8)

    if legacy:
        # Select the real readiness source. Health cards are paged by available width.
        button("today-health-details", "Health details", timeout=8)

        direction = "next"
        controls = {"readiness-trigger-gateway", "workstation-health-previous", "workstation-health-next"}

        def health_action():
            nodes = find_many(controls, controls)
            key = gateway_step(nodes, direction)
            if key is None:
                return None
            return key, nodes[key]

        for _ in range(12):
            key, node = wait_for(health_action, app, "Gateway check or health navigation",
                                 timeout=8, retry_stale_node=True)
            require(node.queryAction().doAction(0), f"Could not activate {key}")
            if key == "readiness-trigger-gateway":
                break
            direction = key.rsplit("-", 1)[1]
            time.sleep(0.3)
        wait_for(lambda: find("readiness-details-gateway"), app, "expanded Gateway", timeout=8,
                 retry_stale_node=True)

    def shown_drawer():
        drawer = find(DRAWER)
        bell = find(INBOX_DISMISS, button=True)
        if (screen_bounds(drawer, atspi) is not None and screen_bounds(bell, atspi) is not None
                and (bell.name or "").startswith("Close Inbox")):
            return drawer
        return None

    def shown_composer():
        if shown_drawer() is None:
            return None
        wrapper = find(COMPOSER)
        if wrapper is None:
            return None
        # Rune Kit gives the outer styled TextArea the application key. Focus
        # and text belong to its named editable child, not the containing box.
        fields = [
            node for node in descendants(wrapper)
            if node.name == COMPOSER_LABEL
            and node.getState().contains(atspi.STATE_EDITABLE)
            and screen_bounds(node, atspi) is not None
        ]
        require(len(fields) <= 1, "Inbox exposed more than one editable question field")
        return fields[0] if fields else None

    button(INBOX_TOOLBAR)
    wait_for(shown_drawer, app, "Inbox drawer opened from toolbar", timeout=4)
    require(find("inbox-close") is None, "The Inbox still shows the text Close button")
    button(INBOX_DISMISS, timeout=4)
    wait_for(lambda: True if shown_drawer() is None else None, app, "Inbox drawer closed", timeout=4)
    button(INBOX_TOOLBAR, timeout=4)
    drawer = wait_for(shown_drawer, app, "Inbox drawer reopened from toolbar", timeout=4)

    if not legacy:
        def visible_node(key, *, enabled=False):
            node = find(key)
            if (screen_bounds(node, atspi) is not None
                    and (not enabled or node.getState().contains(atspi.STATE_ENABLED))):
                return node
            return None

        def click_node(node):
            x, y, width, height = screen_bounds(node, atspi)
            subprocess.run(["xdotool", "mousemove", str(x + width // 2), str(y + height // 2),
                            "click", "1"], check=True, timeout=5)

        assistant_tab = wait_for(lambda: visible_node("inbox-tab-assistant"), app,
                                 "guided Assistant tab", timeout=8, retry_stale_node=True)
        click_node(assistant_tab)
        starter = wait_for(lambda: visible_node("inbox-qa-starter-unresolved-checks", enabled=True),
                           app, "enabled Guided General question for the unseeded workstation",
                           timeout=30, retry_stale_node=True)
        prompt = starter.name
        require(starter.getRole() == atspi.ROLE_LINK and prompt == "Which status checks are unresolved?"
                and shown_composer() is None and visible_node("inbox-qa-general-briefing") is not None,
                "Guided General displayed an unexpected starter, briefing, or editor")
        records = read_journal()
        capabilities = [row for row in records if row.get("op") == "qa_settings_capabilities"]
        companions = [row["companion_pid"] for row in records if "companion_pid" in row]
        require(len(capabilities) == len(companions) == 1
                and capabilities[0].get("supports_guided_inbox") is True
                and capabilities[0].get("supports_threads") is True
                and not any(row.get("op") == "qa_turn_submit" for row in records),
                "the exact companion did not open Guided General with a fresh conversation")
        subprocess.run(["scrot", "--overwrite", str(output / "general-starters.png")], check=True, timeout=5)
        click_node(starter)

        def admitted():
            turns = [row for row in read_journal() if row.get("op") == "qa_turn_submit"]
            if not turns:
                return None
            require(len(turns) == 1 and turns[0].get("general_thread") is True,
                    "the starter did not submit exactly one General turn")
            return turns[0]["turn_id"]

        turn_id = wait_for(admitted, app, "one accepted Guided General question", timeout=10)

        def finished():
            require(admitted() == turn_id, "the active General turn changed")
            pages = event_pages(read_journal(), turn_id)
            if pages and pages[-1]["state"] in TERMINAL and find("inbox-qa-stop") is None:
                return pages

        pages = wait_for(finished, app, "settled Guided General answer", timeout=22, retry_stale_node=True)
        answer = settled_turn(pages, {"findings": pages[-1]["findings"][:1]}, "answered")
        button(SOURCES_TOGGLE, timeout=5)

        def catalog_citation():
            for index in range(len(answer["findings"])):
                citation = find_citation(turn_id, index)
                if screen_bounds(citation, atspi) is not None:
                    details = citation_details(citation)
                    if (len(details) == 4 and details[:2] == ("Actor catalog", "actor_catalog")
                            and details[3].startswith("Observed ")):
                        return details
            return None

        catalog = wait_for(catalog_citation, app, "Guided Sources for the unseeded Actor catalog",
                           timeout=5, retry_stale_node=True)
        require(shown_composer() is None, "Guided General exposed an editable composer after the reply")
        require_no_seed()
        subprocess.run(["scrot", "--overwrite", str(output / "general-sources.png")],
                       check=True, timeout=5)
        result = {
            "source_sha": digests["source_sha"], "target": digests["target"], "graphical": "x11",
            "guided_inbox_negotiated": True, "bundled_worker": True, "starter": prompt,
            "source_id": catalog[1], "terminal_state": answer["state"],
            "terminal_events": answer["terminal_events"],
        }
        (output / "guided-inbox.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
        return

    def attach_gateway():
        require(shown_composer() is None, "General must not expose a free-form editor")
        # History transitions replace the pin node. Require stable geometry on
        # two fresh reads before issuing a single pointer click.
        previous = None

        def stable_pin():
            nonlocal previous
            try:
                bounds = screen_bounds(find("inbox-qa-pin-source", button=True), atspi)
            except NotImplementedError:
                # AT-SPI can drop the Component interface on a retiring node.
                bounds = None
            stable = bounds == previous
            previous = bounds
            return bounds if stable else None

        x, y, width, height = wait_for(stable_pin, app, "visible attachment control",
                                       timeout=110, retry_stale_node=True)
        subprocess.run(["xdotool", "mousemove", str(x + width // 2), str(y + height // 2),
                        "click", "1"], check=True, timeout=5)
        wait_for(lambda: find("inbox-qa-attached-source", label="Attached evidence: Readiness: gateway"),
                 app, "explicit Gateway attachment", timeout=8, retry_stale_node=True)

    def focus_composer():
        field = shown_composer()
        if field is None:
            return None
        if field.getState().contains(atspi.STATE_FOCUSED):
            return field
        require(field.queryComponent().grabFocus(), "Fleetworks composer rejected accessible focus")
        return None

    initial_thinking = set()

    def enter_draft(text, *, timeout=20, thinking_companion=None):
        def ready_composer():
            field = focus_composer()
            if field is not None and thinking_companion is not None:
                # The previous Ready state can outlast the worker Stop is reaping.
                if release_gate(thinking_companion, worker, initial_thinking=initial_thinking) is None:
                    return None
            return field

        description = ("focused QA composer and a new isolated worker with Thinking released"
                       if thinking_companion is not None else "focused editable QA composer")
        wait_for(ready_composer, app, description, timeout=timeout)
        subprocess.run(["xdotool", "key", "--clearmodifiers", "ctrl+a"], check=True, timeout=5)
        if text:
            subprocess.run(["xdotool", "type", "--clearmodifiers", text], check=True, timeout=5)
        else:
            subprocess.run(["xdotool", "key", "--clearmodifiers", "BackSpace"], check=True, timeout=5)

    def verify_draft(text):
        wait_for(focus_composer, app, "focused editable QA composer", timeout=8)
        # Prove this copy came from the current editor even when the preceding turn
        # used the same question. The display and its clipboard belong to this fixture.
        sentinel = ("qa-copy-" + secrets.token_hex(8)).encode()
        subprocess.run(["xclip", "-selection", "clipboard", "-in"], input=sentinel,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True, timeout=3)
        wait_for(lambda: True if read_x11_clipboard() == sentinel else None, app,
                 "unique X11 clipboard sentinel", timeout=3)
        subprocess.run(["xdotool", "key", "--clearmodifiers", "ctrl+a", "ctrl+c"], check=True, timeout=5)
        wait_for(lambda: True if read_x11_clipboard() == text.encode() else None, app,
                 "exact draft copied from the focused QA composer", timeout=5)

    def submit(question, *, timeout=20, thinking_companion=None):
        enter_draft(question, timeout=timeout, thinking_companion=thinking_companion)
        wait_for(lambda: find("inbox-qa-send", button=True), app, "enabled Inbox Send action", timeout=8)
        verify_draft(question)
        submitted_at = time.monotonic()
        # Submit via the already-focused composer, using the same keyboard path as an operator.
        subprocess.run(["xdotool", "key", "--clearmodifiers", "Return"], check=True, timeout=5)
        return submitted_at

    def held_turn(expected_admissions, submitted_at, checkpoint):
        records = read_journal()
        admitted = [row for row in records if row.get("op") == "qa_turn_submit"]
        if len(admitted) < expected_admissions:
            return None
        require(len(admitted) == expected_admissions, "the UI submitted more exchanges than expected")
        pages = event_pages(records, admitted[-1]["turn_id"])
        terminal = next((page for page in pages if page["state"] in TERMINAL), None)
        if terminal is not None:
            elapsed_ms = (time.monotonic() - submitted_at) * 1000
            last_running = next((page for page in reversed(pages) if page["state"] == "running"), None)
            cursor = last_running["cursor"] if last_running is not None else None
            findings = len(last_running["findings"]) if last_running is not None else 0
            raise AssertionError(
                f"{checkpoint} reached {terminal['state']} at cursor {terminal['cursor']} "
                f"before release, {elapsed_ms:.1f} ms after submit. "
                f"Last Running cursor {cursor}, {findings} committed findings."
            )
        if not pages or pages[-1]["state"] != "running":
            return None
        companions = [row["companion_pid"] for row in records if "companion_pid" in row]
        require(len(companions) == 1, "expected one IPC companion")
        return pages[-1], companions[0]

    def first_frame(expected_admissions, submitted_at, *, expanded):
        checkpoint = "first finding with Sources open" if expanded else "first finding with Sources collapsed"
        held = held_turn(expected_admissions, submitted_at, checkpoint)
        if held is None or len(held[0]["findings"]) != 1:
            return None
        page, companion = held
        turn_id = page["turn_id"]
        stop_key = "inbox-qa-stop"
        first_key, second_key = (f"chat-citation-{turn_id}-{index}" for index in range(2))
        nodes = find_many({stop_key, SOURCES_TOGGLE, SOURCES_CONTENT, SOURCES_BACK, first_key, second_key},
                          {stop_key, SOURCES_TOGGLE, SOURCES_BACK}, within=drawer)
        stop = screen_bounds(nodes.get(stop_key), atspi)
        if stop is None:
            return None
        sources = sources_ready(turn_id, expanded=expanded, nodes=nodes)
        if sources is None:
            return None
        require(second_key not in nodes, "the drawer showed another citation before release")
        return page, companion, sources, stop

    def thinking_control():
        nodes = find_many({TRACE_TOGGLE, "inbox-qa-stop"}, {TRACE_TOGGLE, "inbox-qa-stop"})
        brain = nodes.get(TRACE_TOGGLE)
        if (screen_bounds(brain, atspi) is not None
                and screen_bounds(nodes.get("inbox-qa-stop"), atspi) is not None
                and re.fullmatch(r"View thinking trace, \d+(?:\.\d+)? seconds?",
                                 brain.name or "")):
            return brain
        return None

    # Gateway readiness binds to one short live observation. The operational
    # freshness window must cover Sources and release, with screenshots after it.
    attach_gateway()
    wait_for(focus_composer, app, "focused editable QA composer", timeout=110)
    companions = [row["companion_pid"] for row in read_journal() if "companion_pid" in row]
    require(len(companions) == 1, "expected one IPC companion before the first Thinking pass")
    started = submit(GATEWAY_QUESTION, timeout=110, thinking_companion=companions[0])
    _, _, toggle, _ = wait_for(lambda: first_frame(1, started, expanded=False), app,
                               "collapsed Sources for the first finding and enabled Stop", timeout=16, interval=0.03)
    first_ms = round((time.monotonic() - started) * 1000, 1)
    require(toggle.queryAction().doAction(0), "Fleetworks could not activate Sources")
    early, companion, citation, _ = wait_for(lambda: first_frame(1, started, expanded=True), app,
                                            "an early citation and enabled Stop", timeout=4, interval=0.03)
    early_citation = citation_details(citation)
    release_gate(companion, worker)
    released_ms = round((time.monotonic() - started) * 1000, 1)
    require(len(early_citation) == 4 and early_citation[:2] == ("Gateway", "gateway")
            and early_citation[2].startswith("Gateway ") and early_citation[3].startswith("Observed "),
            "the early Gateway citation omitted its title, source ID, observation, or time")

    def completed_frame():
        records = read_journal()
        pages = event_pages(records, early["turn_id"])
        if not pages or pages[-1]["state"] not in TERMINAL:
            return None
        require(len([row for row in records if row.get("op") == "qa_turn_submit"]) == 1,
                "the UI admitted another turn during completion")
        terminal_ms = (time.monotonic() - started) * 1000
        final = settled_turn(
            pages, early, "answered",
            timing=(f"; first finding {first_ms:.1f} ms, gate released {released_ms:.1f} ms, "
                    f"terminal observed {terminal_ms:.1f} ms after submit"),
        )
        if find("inbox-qa-stop") is not None:
            return None
        citation = sources_ready(final["turn_id"], expanded=True)
        if citation is None or citation_details(citation) != early_citation:
            return None
        count = len(final["findings"])
        require(count == 1 and find_citation(final["turn_id"], 1) is None,
                "drawer citations do not match the single canonical Gateway observation")
        return final

    final = wait_for(completed_frame, app, "completion in the same drawer", timeout=12)
    completion_ms = round((time.monotonic() - started) * 1000, 1)
    subprocess.run(["scrot", "--overwrite", str(output / "completed-sources.png")], check=True, timeout=5)
    button(SOURCES_BACK, "Back to reply", timeout=4)

    def completed_reply():
        sources = sources_ready(final["turn_id"], expanded=False)
        question_time = message_time("question")
        clock_bounds = screen_bounds(message_time("answer"), atspi)
        if sources is None or question_time is None or clock_bounds is None:
            return None
        reply = screen_bounds(find("chat-message-inbox-qa-answer"), atspi)
        timer = screen_bounds(find(RESPONSE_TIME), atspi)
        sources_bounds = screen_bounds(sources, atspi)
        thinking = screen_bounds(find(TRACE_TOGGLE), atspi)
        context = screen_bounds(find(CONTEXT_METER), atspi)
        if any(bounds is None for bounds in (reply, timer, sources_bounds, thinking, context)):
            return None
        clock_x, clock_y, clock_w, clock_h = clock_bounds
        timer_x, timer_y, timer_w, timer_h = timer
        require(clock_x + clock_w <= timer_x <= reply[0] + reply[2] - timer_w
                and max(clock_y, timer_y) < min(clock_y + clock_h, timer_y + timer_h)
                and reply[1] <= timer_y <= reply[1] + reply[3] - timer_h,
                "The response time is not at the right of the reply timestamp row")
        source_right = sources_bounds[0] + sources_bounds[2]
        thinking_right = thinking[0] + thinking[2]
        footer_center = (sources_bounds[0] + context[0] + context[2]) / 2
        require(source_right <= thinking[0] and thinking_right <= context[0]
                and abs(thinking[0] + thinking[2] / 2 - footer_center) <= 2,
                "Thinking time is not centered between Sources and the context meter")
        return True

    wait_for(completed_reply, app, "the completed reply, timestamps, duration and context", timeout=8)
    subprocess.run(["scrot", "--overwrite", str(output / "completed-turn.png")], check=True, timeout=5)

    require(shown_composer() is None, "The Gateway attachment was not consumed")
    button("inbox-qa-quick-memory", "Memory usage", timeout=20)
    # The metric checks use the settled reply. Pre-arm the Writing release
    # before polling the accessibility tree.
    release_gate(companion, worker)

    def grounded_memory(*, expanded):
        records = read_journal()
        admitted = [row for row in records if row.get("op") == "qa_turn_submit"]
        if len(admitted) < 2:
            return None
        require(len(admitted) == 2, "the GUI submitted more than one metric turn")
        pages = event_pages(records, admitted[-1]["turn_id"])
        if not pages or pages[-1]["state"] not in TERMINAL:
            return None
        turn = pages[-1]
        sample = turn["memory_observation"]
        require(turn["turn_id"] != final["turn_id"] and turn["state"] == "answered"
                and turn.get("general_thread") is False and len(turn["findings"]) == 1 and sample is not None,
                "the metric did not resolve to one frozen memory observation")
        expected_text = host_utilization_text("API host memory usage", sample["value"])
        sources = sources_ready(turn["turn_id"], expanded=expanded)
        if sources is None:
            return None
        if expanded:
            observation = citation_details(sources)
            if (len(observation) != 4 or observation[:2] != ("API host memory usage", "memory")
                    or observation[2] != expected_text or observation[3] != f"Observed {sample['observed_at']}"):
                return None
            require(find("inbox-qa-sources-group-Host metric") is not None,
                    "the memory observation was not grouped as a host metric")
        else:
            answer = find("chat-message-inbox-qa-answer")
            allowed_text = {intro + expected_text
                            for intro in ("", "Here is the current status. ", "Here are the current checks. ")}
            if answer is None or not any(
                node.name in allowed_text and screen_bounds(node, atspi) is not None
                for node in descendants(answer)
            ):
                return None
        require(find_citation(turn["turn_id"], 1) is None and find("inbox-qa-stop") is None,
                "the completed memory answer showed unrelated evidence or an unfinished turn")
        return sample

    wait_for(lambda: grounded_memory(expanded=False), app,
             "grounded memory reading with collapsed Sources", timeout=16)
    subprocess.run(["scrot", "--overwrite", str(output / "grounded-memory.png")], check=True, timeout=5)
    button(SOURCES_TOGGLE)
    memory = wait_for(lambda: grounded_memory(expanded=True), app,
                      "grounded memory reading and its original timestamp", timeout=4)
    subprocess.run(["scrot", "--overwrite", str(output / "grounded-memory-sources.png")], check=True, timeout=5)
    button(SOURCES_BACK, "Back to reply", timeout=4)
    wait_for(lambda: grounded_memory(expanded=False), app, "memory reply restored after Sources", timeout=8)

    def transcript_shows(question, *, hidden_arrow=None):
        message = find("chat-message-inbox-qa-question")
        if message is None or hidden_arrow is not None and find(hidden_arrow) is not None:
            return None
        return next((node for node in descendants(message)
                     if node.name == question and screen_bounds(node, atspi) is not None), None)

    button(PREVIOUS_EXCHANGE, "Previous exchange", timeout=12)
    wait_for(lambda: transcript_shows(GATEWAY_QUESTION, hidden_arrow=PREVIOUS_EXCHANGE),
             app, "oldest readiness exchange with the previous arrow hidden", timeout=8)
    wait_for(lambda: focused_button(NEXT_EXCHANGE, "Next exchange"), app,
             "keyboard focus on the newer arrow at the oldest exchange", timeout=8)
    button(SOURCES_TOGGLE, timeout=8)
    previous_source = wait_for(lambda: sources_ready(final["turn_id"], expanded=True),
                               app, "previous exchange with its original source", timeout=8)
    require(citation_details(previous_source) == early_citation,
            "history replaced the previous exchange's original citation")
    subprocess.run(["scrot", "--overwrite", str(output / "previous-exchange-sources.png")], check=True, timeout=5)
    wait_for(lambda: focused_button(SOURCES_BACK, "Back to reply"), app,
             "keyboard focus on Back to reply", timeout=8)
    subprocess.run(["xdotool", "key", "--clearmodifiers", "space"], check=True, timeout=5)
    wait_for(lambda: transcript_shows(GATEWAY_QUESTION, hidden_arrow=PREVIOUS_EXCHANGE),
             app, "oldest readiness reply restored after Sources", timeout=8)
    wait_for(lambda: focused_button(SOURCES_TOGGLE), app,
             "focus restored to the original source trigger", timeout=8)
    subprocess.run(["scrot", "--overwrite", str(output / "previous-exchange.png")], check=True, timeout=5)

    def focused_next_exchange():
        focused = focused_button(NEXT_EXCHANGE, "Next exchange")
        if focused is not None:
            return focused
        arrow = find(NEXT_EXCHANGE, label="Next exchange", button=True)
        if screen_bounds(arrow, atspi) is not None:
            require(arrow.queryComponent().grabFocus(), "the next exchange arrow rejected accessible focus")
        return None

    # Space activates the focused native control. Return is reserved for a default action.
    wait_for(focused_next_exchange, app, "keyboard focus on the newer exchange arrow", timeout=8)
    subprocess.run(["xdotool", "key", "--clearmodifiers", "space"], check=True, timeout=5)
    wait_for(lambda: transcript_shows(MEMORY_QUESTION, hidden_arrow=NEXT_EXCHANGE),
             app, "latest memory exchange with the next arrow hidden", timeout=8)
    require(len([row for row in read_journal() if row.get("op") == "qa_turn_submit"]) == 2,
            "browsing the transcript submitted another turn")

    attach_gateway()
    cancel_started = submit(GATEWAY_QUESTION)
    _, _, toggle, _ = wait_for(lambda: first_frame(3, cancel_started, expanded=False), app,
                               "a separate Running turn with collapsed Sources", timeout=16, interval=0.03)
    require(toggle.queryAction().doAction(0), "Fleetworks could not activate Sources")
    pending, cancel_companion, citation, position = wait_for(
        lambda: first_frame(3, cancel_started, expanded=True), app,
        "a separate Running turn with its first citation", timeout=4, interval=0.03,
    )
    cancel_citation = citation_details(citation)
    require(cancel_companion == companion and pending["turn_id"] != final["turn_id"],
            "Stop used a different companion or the completed turn")

    def canceled_view():
        stop_key = "inbox-qa-stop"
        citation_key = f"chat-citation-{pending['turn_id']}-0"
        nodes = find_many({stop_key, SOURCES_TOGGLE, SOURCES_CONTENT, SOURCES_BACK, citation_key},
                          {SOURCES_TOGGLE, SOURCES_BACK})
        if stop_key in nodes:
            return None
        citation = sources_ready(pending["turn_id"], expanded=True, nodes=nodes)
        if citation is not None and citation_details(citation) == cancel_citation:
            return True

    # Measure the visible change in the open Sources view. The journal audit
    # below then verifies that this change belongs to the same canceled request.
    visible_cancel_ms = measure_visible_cancellation(position, canceled_view, app)

    def canceled_frame():
        records = read_journal()
        stopped = [row for row in records if row.get("op") == "qa_cancel"]
        audits = [row for row in records if row.get("op") == "qa_cancel_audit"]
        if not stopped or not audits or find("inbox-qa-stop") is not None:
            return None
        require(len(stopped) == len(audits) == 1 and stopped[0]["turn_id"] == audits[0]["turn_id"] == pending["turn_id"],
                "Stop or the event audit targeted a different turn")
        canceled = settled_turn([audits[0]], pending, "canceled")
        require(stopped[0]["state"] == "canceled" and stopped[0]["cursor"] == canceled["cursor"]
                and canceled["cursor"] == pending["cursor"] + 1,
                "Stop did not add exactly one terminal cursor to the held turn")
        citation = sources_ready(canceled["turn_id"], expanded=True)
        if citation is None or citation_details(citation) != cancel_citation:
            return None
        return canceled

    canceled = wait_for(canceled_frame, app, "the retained canceled turn after clicking Stop", timeout=12)
    subprocess.run(["scrot", "--overwrite", str(output / "canceled-sources.png")], check=True, timeout=5)
    button(SOURCES_BACK, "Back to reply", timeout=4)

    def stopped_reply():
        issue_key = "inbox-qa-execution-issue"
        description_key = "inbox-qa-execution-issue-description"
        citation_key = f"chat-citation-{canceled['turn_id']}-0"
        hidden = {"chat-message-inbox-qa-answer", "inbox-qa-stop", COMPOSER}
        visible = {issue_key, description_key}
        keys = visible | hidden | {SOURCES_CONTENT, SOURCES_BACK, SOURCES_TOGGLE, citation_key}
        live_drawer = find(DRAWER)
        if live_drawer is None:
            return None
        nodes = find_many(keys, {SOURCES_BACK, SOURCES_TOGGLE}, within=live_drawer)
        if hidden.intersection(nodes) or any(screen_bounds(nodes.get(key), atspi) is None for key in visible):
            return None
        if sources_ready(canceled["turn_id"], expanded=False, nodes=nodes) is None:
            return None
        # Generator availability can add another line while the canceled worker retires.
        if not (nodes[description_key].name or "").startswith("The backend stopped generating this reply."):
            return None
        return next((node for node in descendants(nodes[issue_key])
                     if node.name == "Reply stopped" and screen_bounds(node, atspi) is not None), None)

    wait_for(stopped_reply, app, "the stopped reply after closing its retained Sources",
             timeout=8, retry_stale_node=True)
    subprocess.run(["scrot", "--overwrite", str(output / "canceled-turn.png")], check=True, timeout=5)

    # Stop retires the worker held during Writing. Release the replacement's
    # initial Thinking gate while it is ready, then hold its first notification draft delta.
    trace_admissions = 4
    wait_for(lambda: find("inbox-qa-quick-notifications", button=True), app,
             "notification starter after Stop", timeout=110)
    wait_for(lambda: release_gate(cancel_companion, worker, initial_thinking=initial_thinking),
             app, "new isolated worker with Thinking released", timeout=110)
    trace_started = time.monotonic()
    button("inbox-qa-quick-notifications", "Top notifications", timeout=8)
    wait_for(lambda: held_turn(trace_admissions, trace_started, "notification turn startup"),
             app, "the notification turn to start after Stop", timeout=110)

    def held_notification_reply():
        held = held_turn(trace_admissions, trace_started, "notification Writing")
        if held is None or transcript_shows(TRACE_QUESTION) is None:
            return None
        brain = thinking_control()
        answer = find("chat-message-inbox-qa-answer")
        if brain is None or answer is None or not any(
            node.name == "Draft · unverified" and screen_bounds(node, atspi) is not None
            for node in descendants(answer)
        ):
            return None
        page, companion = held
        return page, companion, brain

    def context_usage(node, label):
        if screen_bounds(node, atspi) is None or node.name != label:
            return None
        try:
            value = node.queryValue()
            used, window = value.currentValue, value.maximumValue
        except NotImplementedError:
            count = re.fullmatch(r"(\d+) of (\d+) tokens", node.description or "")
            if count is None:
                return None
            used, window = map(int, count.groups())
        stage = "thinking" if label == "Thinking context window" else "writing"
        windows = {DEFAULT_INFERENCE_PROFILE[f"{stage}_input_target"],
                   DEFAULT_INFERENCE_PROFILE[f"{stage}_input_max"]}
        require(window in windows and 0 < used <= window and int(used) == used,
                f"{label} has invalid usage {used} of {window} tokens")
        return {"input_tokens": int(used), "window_tokens": int(window)}

    def visible_trace(*, running):
        require(find(COMPOSER) is None, "General trace exposed an unscoped editor")
        keys = {TRACE_CONTENT, TRACE_BACK, "inbox-qa-trace-text", CONTEXT_METER}
        buttons = {TRACE_BACK}
        if running:
            keys.add("inbox-qa-stop")
            buttons.add("inbox-qa-stop")
        nodes = find_many(keys, buttons)
        if all(screen_bounds(nodes.get(key), atspi) is not None for key in keys):
            return context_usage(nodes[CONTEXT_METER], "Thinking context window")
        return None

    trace_early, trace_companion, brain = wait_for(
        held_notification_reply, app, "timed Thinking control with the held notification draft", timeout=16,
    )
    require(trace_companion == companion and not trace_early["findings"],
            "the notification-only trace fixture switched companions or acquired unrelated evidence")
    thinking_label = brain.name
    require(brain.queryAction().doAction(0), "Fleetworks could not open the Thinking trace")
    thinking_usage = wait_for(lambda: visible_trace(running=True), app,
                              "Thinking meter and Stop with the General editor absent", timeout=4)
    subprocess.run(["scrot", "--overwrite", str(output / "thinking-trace-while-writing.png")],
                   check=True, timeout=5)
    button(TRACE_BACK, "Back to transcript", timeout=4)
    wait_for(lambda: focused_button(TRACE_TOGGLE, thinking_label), app,
             "focus returned to the timed Thinking control", timeout=4)
    _, _, brain = wait_for(held_notification_reply, app, "held notification draft restored after the trace", timeout=4)
    require(brain.queryAction().doAction(0), "Fleetworks could not reopen the Thinking trace")
    require(wait_for(lambda: visible_trace(running=True), app, "reopened Thinking meter", timeout=4)
            == thinking_usage, "Thinking usage changed when reopening the same trace")
    release_gate(trace_companion, worker)
    trace_released_ms = round((time.monotonic() - trace_started) * 1000, 1)

    def completed_trace():
        pages = event_pages(read_journal(), trace_early["turn_id"])
        if not pages or pages[-1]["state"] not in TERMINAL:
            return None
        elapsed_ms = (time.monotonic() - trace_started) * 1000
        final_trace = settled_turn(
            pages, trace_early, "answered",
            timing=f"; trace gate released at {trace_released_ms} ms, terminal observed at {elapsed_ms:.1f} ms",
        )
        if find("inbox-qa-stop") is not None:
            return None
        usage = visible_trace(running=False)
        if usage is not None:
            require(usage == thinking_usage, "Writing completion replaced the open Thinking usage")
            return final_trace
        return None

    wait_for(completed_trace, app, "Thinking meter retained after Writing completes", timeout=12)
    button(TRACE_BACK, "Back to transcript", timeout=4)
    wait_for(lambda: focused_button(TRACE_TOGGLE, thinking_label), app,
             "accepted timed Thinking control restored after completion", timeout=4)
    writing_usage = wait_for(lambda: context_usage(find(CONTEXT_METER), "Model context window"),
                             app, "Writing usage restored on return to the reply", timeout=4)
    subprocess.run(["scrot", "--overwrite", str(output / "writing-context-after-trace.png")],
                   check=True, timeout=5)

    unsent = "Keep this draft when reopening the transcript."
    attach_gateway()
    enter_draft(unsent)
    button(TRANSCRIPT_TOGGLE, "Collapse transcript", timeout=4)

    def collapsed_transcript():
        strip = screen_bounds(find(COLLAPSED_TRANSCRIPT), atspi)
        expand = screen_bounds(find(TRANSCRIPT_TOGGLE, button=True, label="Expand transcript"), atspi)
        if strip is None or expand is None:
            return None
        if any(screen_bounds(find(key), atspi) is not None for key in (COMPOSER, CONTEXT_METER)):
            return None
        require(strip[0] <= expand[0] and expand[0] + expand[2] <= strip[0] + strip[2],
                "the Expand control does not fit the bottom strip")
        return True

    wait_for(collapsed_transcript, app, "collapsed compatibility transcript and hidden composer", timeout=4)
    subprocess.run(["scrot", "--overwrite", str(output / "transcript-collapsed.png")], check=True, timeout=5)
    button(TRANSCRIPT_TOGGLE, "Expand transcript", timeout=4)
    wait_for(lambda: transcript_shows(TRACE_QUESTION), app, "the same question after reopening", timeout=4)
    require(wait_for(lambda: context_usage(find(CONTEXT_METER), "Model context window"), app,
                     "reopened Writing meter", timeout=4) == writing_usage,
            "reopening the transcript changed the current context meter")
    verify_draft(unsent)
    require(sum(row.get("op") == "qa_turn_submit" for row in read_journal()) == trace_admissions,
            "collapsing and reopening submitted the draft")

    require_no_seed()
    receipts = [row["transport_attestation"] for row in read_journal() if "transport_attestation" in row]
    require(len(receipts) == 1, "Expected one actual packaged companion handshake")
    result = {
        "runtime": receipts[0]["transport"], "transport_attestation": receipts[0],
        "target": digests["target"], "source_sha": digests["source_sha"],
        "graphical": "x11", "first_citation_while_running": True,
        "assistant_open_paths": ["inbox_toolbar"], "inbox_closed_and_reopened": True,
        "focused_editable_and_exact_typed_text": True,
        "typed_question_verification": "x11_clipboard",
        "sources_default_collapsed": True, "sources_retained_after_completion": True,
        "sources_retained_after_cancel": True,
        "transcript_previous_and_next": True,
        "transcript_boundary_arrows_hidden": True, "message_times_visible": True,
        "response_duration_and_context_visible": True,
        "thinking_trace_while_writing": thinking_label,
        "thinking_context": thinking_usage, "writing_context": writing_usage,
        "transcript_collapse_preserved_draft": True,
        "inbox_mode": "legacy_compatibility",
        "stop_enabled_before_release": True, "same_turn": True,
        "terminal_state": final["state"], "terminal_events": final["terminal_events"],
        "stop_while_running": True, "cancelled_terminal_state": canceled["state"],
        "cancelled_terminal_events": canceled["terminal_events"],
        "visible_cancel_ms": visible_cancel_ms, "visible_cancel_limit_ms": VISIBLE_CANCEL_LIMIT_MS,
        "visible_cancel_observation": "stop_removed_with_sources_retained",
        "finding_count": len(final["findings"]), "duplicate_findings": 0,
        "first_finding_ms": first_ms, "gate_release_ms": released_ms, "completion_ms": completion_ms,
        "grounded_memory": memory,
        "startup_waited_for_entry": True,
        "manual_actor_validated_rows": BUNDLED_ACTOR_ROWS, "actor_seed_accepted": False,
    }
    (output / "streaming.json").write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps(result))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", type=Path, required=True)
    parser.add_argument("--archive", type=Path, required=True)
    parser.add_argument("--digests", type=Path, required=True)
    parser.add_argument("--gated-worker", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    session = os.environ.get("DBUS_SESSION_BUS_ADDRESS", "")
    display = os.environ.get("DISPLAY", "")
    if not session.startswith("unix:") or not re.fullmatch(r":\d+(\.\d+)?", display):
        parser.error("run inside dbus-run-session and an isolated Xvfb display")
    if [name for _, name in socket.if_nameindex()] != ["lo"]:
        parser.error("run in a fresh Linux network namespace")

    import pyatspi

    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    require(not any(output.iterdir()), "evidence directory must be empty")
    guided_output = output / "guided"
    guided_output.mkdir()
    digests = json.loads(args.digests.read_text())
    require(digests["target"] == "x86_64-unknown-linux-gnu", "expected a Linux x86_64 worker pack")
    bundled_worker = bundled_inbox_worker(args.app, digests)
    require(bundled_worker is not None, "Guided General requires the verified bundled worker")
    run_window(args, pyatspi, guided_output, digests, legacy=False)
    run_window(args, pyatspi, output, digests, legacy=True)


def run_window(args, pyatspi, output, digests, *, legacy):
    with tempfile.TemporaryDirectory(prefix="fleetworks-qa-linux-gui-") as directory:
        home = Path(directory).resolve()
        runtime = home / "run"
        runtime.mkdir(mode=0o700)
        worker = pointer = None
        if legacy:
            worker, pointer = install_gated_fixture(
                args.archive, home / "inbox-qa-pack", args.gated_worker, digests,
            )
        proxy, journal, companion_stderr = companion_proxy(home, args.app, pointer, legacy=legacy)
        desktop_stderr = home / "desktop-stderr.log"
        environment = {**os.environ, "HOME": str(home), "XDG_RUNTIME_DIR": str(runtime),
                       "XDG_CACHE_HOME": str(home / "cache"), "XDG_CONFIG_HOME": str(home / "config"),
                       "XDG_DATA_HOME": str(home / "data"), "XDG_STATE_HOME": str(home / "state")}
        environment.pop("WAYLAND_DISPLAY", None)
        subprocess.run(["gdbus", "call", "--session", "--dest", "org.a11y.Bus",
                        "--object-path", "/org/a11y/bus", "--method", "org.freedesktop.DBus.Properties.Set",
                        "org.a11y.Status", "IsEnabled", "<true>"], env=environment, check=True, timeout=10)
        stderr_fd = os.open(desktop_stderr, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
        with os.fdopen(stderr_fd, "wb") as stderr_file:
            with subprocess.Popen(
                [str(args.app.resolve() / "bin/fleetworks-desktop"), "--diagnostic",
                 "--local-backend-bin", str(proxy)],
                env=environment,
                stderr=stderr_file,
            ) as app:
                try:
                    test_window(app, pyatspi.Registry, pyatspi, worker,
                                digests, journal, output, legacy=legacy)
                except Exception as error:
                    try:
                        retain_focus_diagnostics(app, pyatspi.Registry, pyatspi, output, error)
                    except Exception as diagnostics:
                        print(f"Could not retain AT-SPI diagnostics: {type(diagnostics).__name__}", file=sys.stderr)
                    if app.poll() is None:
                        try:
                            subprocess.run(["scrot", "--overwrite", str(output / "failed-stage.png")], timeout=3)
                        except (OSError, subprocess.TimeoutExpired):
                            pass
                    try:
                        retain_stage_diagnostics(
                            [companion_stderr.with_suffix(".prev"), companion_stderr, desktop_stderr],
                            output,
                        )
                    except Exception as diagnostics:
                        print(f"Could not retain QA stage diagnostics: {type(diagnostics).__name__}", file=sys.stderr)
                    raise
                finally:
                    if app.poll() is None:
                        app.terminate()
                        try:
                            app.wait(timeout=10)
                        except subprocess.TimeoutExpired:
                            app.kill()


if __name__ == "__main__":
    main()
