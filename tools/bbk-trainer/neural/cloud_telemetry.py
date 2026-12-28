"""Optional display hints for the local Venture workspace, with no game payload."""
import hashlib
import json
import math
import os
from pathlib import Path
import re
import socket
import stat
import sys
import time

_WORKSPACE = os.environ.get("FLEETWORKS_CLOUD_WORKSPACE", "")
_ADDRESS = None
_SOCKET = None

_ACTIONS = {"move": "Move", "attack": "Attack", "plant_bomb": "Plant",
            "throw_bomb": "Throw", "field_on": "Field", "field_off": "Release",
            "end_turn": "EndTurn"}
_MODES = {"classic": "Classic", "control": "Control", "discovery": "Discovery",
          "kingdoms": "Kingdoms", "infil": "Infiltration"}
_BASES = {"Planner", "Neural", "Search", "Exploration", "Objective", "Threshold", "TieBreak",
          "CueFusion", "ProbabilityFusion", "ForecastFusion"}


def enabled():
    return bool(_WORKSPACE) and sys.platform in ("linux", "darwin")


def address(workspace):
    if not re.fullmatch(r"[A-Za-z0-9_-]{1,128}", workspace):
        return None
    directory = Path(f"/tmp/fleetworks-{os.geteuid()}")
    info = directory.lstat()
    if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.geteuid() or info.st_mode & 0o077:
        return None
    base = Path(os.environ.get("XDG_DATA_HOME", ""))
    if sys.platform == "darwin":
        base = Path.home()/"Library"/"Application Support"
    elif not base.is_absolute():
        base = Path.home()/".local"/"share"
    scope = os.fsencode(base/"Fleetworks"/workspace)
    return str(directory/(hashlib.sha256(scope).hexdigest()+".a"))


def _emit(mode, options, before, after, initial, winner, basis):
    global _ADDRESS, _SOCKET
    if not enabled() or basis not in _BASES or not mode:
        return
    if any(not math.isfinite(v) or abs(v) > 1e12 for pair in (before, after) if pair for v in pair):
        return
    try:
        if not _ADDRESS:
            _ADDRESS = address(_WORKSPACE)
        if not _ADDRESS:
            return
        if _SOCKET is None:
            sender = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
            sender.setblocking(False)
            _SOCKET = sender
        body = dict(mode=mode, options=options, before=before, after=after,
                    initial=initial, winner=winner, basis=basis)
        packet = bytes([2])+int(time.time()).to_bytes(8, "big")+json.dumps(
            body, separators=(",", ":"), allow_nan=False).encode("ascii")
        if len(packet) <= 384:
            _SOCKET.sendto(packet, _ADDRESS)
    except (OSError, ValueError, OverflowError, RuntimeError):
        # A missing, busy or disconnected display cannot change a decision.
        return


def board(row, logits, selected, *, greedy=None, refined=None, basis="Neural"):
    """Report a real choice. No coordinates, hidden state or command contents."""
    if not enabled() or row.get("forced"):
        return
    actions = row.get("actions", ())
    if len(actions) < 2 or len(logits) != len(actions) or selected not in range(len(actions)):
        return
    mode = _MODES.get(str(row.get("observation", {}).get("board", {}).get("mode")).lower())
    if mode == "Discovery" and os.environ.get("FLEETWORKS_BBK_DISCOVERY_V2") == "1":
        mode = "DiscoveryV2"
    indices = sorted(range(len(actions)), key=lambda i: -logits[i])
    if greedy is None:
        greedy = indices[0]
    if greedy != indices[0] or not mode:
        return
    rival = selected if selected != greedy else indices[1]
    opts = [_ACTIONS.get(actions[i].get("kind"), "Route") for i in (greedy, rival)]
    scores = [float(logits[i]) for i in (greedy, rival)]
    if basis in ("Search", "Exploration") or selected != greedy:
        post = None if refined is None else [float(refined[i]) for i in (greedy, rival)]
        _emit(mode, opts, scores, post, 0, int(selected != greedy), basis)
    else:
        _emit(mode, opts, None, scores, None, 0, "TieBreak" if scores[0] == scores[1] else basis)


def _choice(action):
    return {-1: "Stop", 10: "Wait"}.get(action, "Probe")


def lab(domain, candidates, selected, scores=None, *, prior=None, basis="Neural"):
    """Use only visible lab actions. Gate scores cannot be compared with rank logits."""
    if not enabled():
        return
    options = [c.action_id for c in candidates]
    if len(options) < 2 or selected not in options:
        return
    mode = _MODES.get(domain)
    scored = [i for i in options if scores is not None and i in scores]
    if prior and selected in scored and selected in prior:
        ranked = sorted((i for i in scored if i in prior), key=lambda i: (-prior[i], i))
        if len(ranked) > 1 and prior[ranked[0]] > prior[ranked[1]]:
            lead = ranked[0]
            other = selected if lead != selected else max(
                (i for i in ranked if i != selected), key=lambda i: scores[i])
            _emit(mode, [_choice(lead), _choice(other)],
                  [float(prior[lead]), float(prior[other])],
                  [float(scores[lead]), float(scores[other])], 0, int(lead != selected), basis)
            return
    rivals = [i for i in scored if i != selected]
    if selected in scored and not rivals:
        return  # Only one eligible scored action.
    rival = max(rivals, key=lambda i: scores[i]) if rivals else next(i for i in options if i != selected)
    pair = [float(scores[i]) for i in (selected, rival)] if selected in scored else None
    if pair is not None and pair[0] == pair[1]:
        basis = "TieBreak"
    _emit(mode, [_choice(selected), _choice(rival)], None, pair, None, 0, basis)
