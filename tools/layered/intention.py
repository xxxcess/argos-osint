"""Explain measured competition in frozen Studio and Vigil pilot decisions."""
import argparse
import json
from pathlib import Path
import sys

import numpy as np

from cognition_state import weights
from compare import calibrate, decide
from routing import Routed
from topology_pilot import Topology

PANEL = 957901
# Curated examples selected for illustration. Session and tick are zero-based.
CASES = ((1, 627, 11), (0, 335, 1), (1, 855, 10), (0, 84, 1), (1, 886, 9), (0, 830, 1))
TASKS = ("workstation", "vigil")
NODES = (("time shift", "repeated keys", "group patterns", "missing values", "spikes"),
         ("file", "network"))
ACTIONS = (tuple(f"{verb} {k}" for verb in ("Check", "Verify") for k in NODES[0])+("Stop",),
           ("Wait", "Flag file volume", "Flag new files", "Flag network volume", "Flag new destinations"))


def adjusted(raw, mask, cut):
    scores = np.where(mask, raw, -np.inf).astype(float)
    if cut is not None:
        scores[:, 0] += cut
    return scores


def suppress(actor, z, h, early, mask, sender=None):
    """Copy only the actor wrapper. Edges are indexed by receiver, sender."""
    probe = Topology("vigil" if actor.vigil else "workstation", actor.p)
    if sender is None:
        probe.edges.fill(0)
    else:
        probe.edges[:, sender] = 0
    return np.where(mask, early+probe.refine(z, h), -1.e9)


def replace_observation(vigil, x, prev, channel):
    """Hold time, budget, history and available actions fixed."""
    alt = x.copy()
    if vigil:
        # Carry the previous window of one channel, with its coverage and context.
        alt[:, channel:12:2] = prev[:, channel:12:2]
    else:
        # Replace only the newly observed two-value detail with its coarse pair.
        ix = x[:, 12+channel] > 0
        alt[ix, 10:12] = x[ix, 2*channel:2*channel+2]
    return alt


def extract(core, task, seed, w):
    actor = Topology(task, w)
    v = int(actor.vigil)
    cut = calibrate(core, Routed(task, w, "always")) if v else None
    env = core.make(task, PANEL, 1024, True)
    x, mask = env.reset()
    state = prev = None
    examples = []
    history = {i: [] for domain, i, _ in CASES if v == domain}
    stats = dict(task=task, fit=seed, panel=PANEL, fingerprint=core.fingerprint(w),
                 cutoff=cut, decisions=0, changes=0, message_sensitive=0, reversals=0)
    for tick in range(env.horizon):
        z, h, _, early = actor.direct(x, mask, state)
        full = early + actor.refine(z, h)
        initial, final = [decide(a, mask, cut) for a in (early, full)]
        before, after = [adjusted(a, mask, cut) for a in (early, full)]
        valid = mask.sum(1) > 1
        assert np.array_equal(before.argmax(1), initial) and np.array_equal(after.argmax(1), final)
        muted = suppress(actor, z, h, early, mask)
        alone = decide(muted, mask, cut)
        stats["decisions"] += int(valid.sum())
        stats["changes"] += int(((initial != final) & valid).sum())
        stats["message_sensitive"] += int(((alone != final) & valid).sum())
        stats["reversals"] += int(((alone == initial) & (initial != final) & valid).sum())
        first = np.argsort(-before, axis=1)[:, :2]
        last = np.argsort(-after, axis=1)[:, :2]
        # Show two alternatives only when these are the top two at BOTH exits.
        same_pair = (np.sort(first, axis=1) == np.sort(last, axis=1)).all(1)
        eligible = valid & same_pair & (tick > 0)
        if not v:
            eligible &= x[:, 12:17].sum(1) > 0
        for arr in (before, after):
            top = np.take_along_axis(arr, first, axis=1)
            eligible &= abs(top[:, 0]-top[:, 1]) >= .025
        rows = [i for domain, i, j in CASES if v == domain and j == tick and eligible[i]]
        if len(rows):
            probes = []
            for j, name in enumerate(NODES[v]):
                probes.append(("sender", name, suppress(actor, z, h, early, mask, j)))
                alt = replace_observation(v, x, prev, j)
                zz, hh, _, direct = actor.direct(alt, mask, state)
                probes.append(("observation", name, direct+actor.refine(zz, hh)))
            # One-coordinate sensitivity. These artificial hybrids need not be
            # typical observations. They never advance the episode.
            if v:
                indices = (0, 1, 2, 3, 10, 11)
                names = ("file volume", "network volume", "file novelty",
                         "destination novelty", "file context", "network context")
            else:
                indices, names = (10, 11), ("sample signal", "companion feature")
            for col, name in zip(indices, names):
                alt = x.copy()
                if v:
                    alt[:, col] = prev[:, col]
                else:
                    alt[:, col] = x[np.arange(len(x)), 2*x[:, 12:17].argmax(1)+col-10]
                zz, hh, _, direct = actor.direct(alt, mask, state)
                probes.append(("feature", name, direct+actor.refine(zz, hh)))
            probes.append(("all", "all", muted))
            checks = [(kind, name, adjusted(scores, mask, cut), decide(scores, mask, cut))
                      for kind, name, scores in probes]
            for i in rows:
                a, b = map(int, first[i])
                win = int(final[i])

                def pair(scores):
                    return [float(scores[i, a]), float(scores[i, b])]

                trials = []
                for kind, name, scores, pick in checks:
                    if kind == "observation":
                        j = NODES[v].index(name)
                        if v and not (x[i, 8+j] and prev[i, 8+j]):
                            continue
                        if not v and not x[i, 12+j]:
                            continue
                    if scores[i].argmax() != pick[i] or pick[i] not in (a, b):
                        continue
                    trial = dict(kind=kind, name=name, scores=pair(scores), winner=int(pick[i]))
                    if kind == "feature":
                        col = indices[names.index(name)]
                        original = prev[i, col] if v else x[i, 2*x[i, 12:17].argmax()+col-10]
                        if original == x[i, col]:
                            continue
                        trial.update(previous=float(original), current=float(x[i, col]))
                    trials.append(trial)
                examples.append(dict(task=("Dataset Studio", "Vigil")[v], fit=seed,
                                     session=int(i), tick=tick, ids=[a, b], winner=win,
                                     history=list(history[i]), before=pair(before), after=pair(after), trials=trials))
        for i, records in history.items():
            if valid[i]:
                leader, rival = map(int, last[i])
                records.append(dict(step=tick+1, action=ACTIONS[v][leader], rival=ACTIONS[v][rival],
                                    margin=float(after[i, leader]-after[i, rival])))
        prev, state = x, h
        x, mask, *_ = env.step(final)
    assert env.done.all()
    return examples, stats


def describe(row):
    v = int(row["task"] == "Vigil")
    a, b = row["ids"]
    labels = [ACTIONS[v][k] for k in (a, b)]
    cue = ("destination novelty" if max(a, b) == 4 else "file novelty") if v else "sample signal"
    trial = next(t for t in row["trials"] if t["name"] == cue)
    assert trial["winner"] != row["winner"]
    if v:
        assert trial["current"] > trial["previous"]
    else:
        assert trial["current"] < trial["previous"]
    expected = {627: (0, 4, 4), 335: (9, 2, 2), 855: (0, 2, 2),
                84: (8, 10, 10), 886: (4, 0, 4), 830: (10, 5, 10)}
    if expected[row["session"]] != (a, b, row["winner"]):
        raise ValueError("model choice no longer matches the curated observation")
    start = row["before"][0]-row["before"][1]
    final = row["after"][1]-row["after"][0]
    shifts = {
        627: "New destinations stood out. Vigil switched from waiting to an alert.",
        335: "Spikes looked less frequent in the larger sample. Group patterns took the lead.",
        855: "The share of unfamiliar files rose. Vigil switched to a file alert.",
        84: "The larger sample had a lower missing rate. Studio chose to stop.",
        886: "More destinations looked unfamiliar. The alert kept its lead.",
        830: "The time shift weakened in the larger sample. Studio still chose to stop.",
    }
    short = {627: "destination novelty", 855: "file novelty", 886: "destination novelty",
             335: "spike rate", 84: "missing rate", 830: "time shift"}[row["session"]]
    old = "previous" if v else "initial"
    other = ACTIONS[v][trial["winner"]]
    statement = f"Restoring only the {old} {short} score makes “{other}” win."
    winner = labels[int(final > 0)]
    assert ACTIONS[v][row["winner"]] == winner
    return dict(task=row["task"], id=f"{'V' if v else 'S'}{row['session']}.{row['tick']+1}",
                options=labels, before=row["before"], after=row["after"],
                story=[f"“{labels[0]}” led on the first pass.",
                       f"“{labels[1]}” was {start:.2f} points behind.",
                       shifts[row["session"]]], influence=statement,
                feature=short, test=cue, alternative=trial["scores"])


def main(args):
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]/"rl-pilot"))
    import train_rl as core
    args.out.mkdir(parents=True, exist_ok=True)
    chosen, audit = {}, []
    for v, task in enumerate(TASKS):
        w = weights(core, task, 31, args.cache, args.prior)
        examples, summary = extract(core, task, 31, w)
        audit.append(summary)
        for record in examples:
            chosen[v, record["session"], record["tick"]] = record
    data = [chosen[key] for key in CASES]
    cards = [describe(r) for r in data]
    for k, value in (("decisions", cards), ("evidence", data), ("audit", audit)):
        (args.out/(k+".json")).write_text(json.dumps(
            value, indent=2, allow_nan=False, ensure_ascii=False)+"\n")


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("out", type=Path)
    p.add_argument("--cache", type=Path)
    p.add_argument("--prior", type=Path)
    main(p.parse_args())
