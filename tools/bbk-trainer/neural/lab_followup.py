#!/usr/bin/env python3
"""Six controlled research ablations on the actual packaged BBK hybrid MoE.

No production routing, native collection, worker ABI or packaged weights are
changed. The prior experiment is reproduced as part of the calling workflow,
then its freshly fitted semantic checkpoint is exercised on fresh paired seeds.
"""
import argparse
from dataclasses import replace
import hashlib
import json
from pathlib import Path
import time

import torch

from features import Frame
from runner import COMBINED_VARIANT, load_checkpoint
from labs_scenarios import DOMAINS, FAMILIES, STOP, WAIT, generate_scenarios
from two_labs_benchmark import observation_frame, summary, paired, evaluate, sha256, p95
from lab_calibration import fit_auxiliary, calibration_summary
from lab_information import fit_forecast

AUX_TRAIN_SEED = 601327
CALIB_SEED = 740593
HELDOUT_SEEDS = (1026851, 1203947)
TRAIN_PER_FAMILY = 30
CALIB_PER_FAMILY = 12
TEST_PER_FAMILY = 24
STOP_OPPORTUNITY = .30
# The original comparison informed this arm. Use fresh layouts for confirmation.
CONFIRMATION_SEEDS = (1713623, 2017619)
GUARDED_POLICIES = ("semantic_native", "domain_cues", "adaptive", "cues_budget",
                    "plain_probability_budget", "plain_probability_guarded")
GUARDED_CONTRASTS = tuple(("guarded_vs_" + name, "plain_probability_guarded", name)
                          for name in GUARDED_POLICIES[:-1])
GUARD_MAX_HIT = .10
MOE_WEIGHT = .35
FIXED_WAIT_CUE = .54
POLICIES = (
    "original_moe", "semantic_native", "domain_cues", "adaptive", "systematic", "random",
    "semantic_budget", "semantic_independent_stop_raw", "semantic_independent_stop",
    "cues_budget", "hybrid_cue_budget", "semantic_reset_budget", "semantic_domain_memory_budget",
    "plain_probability_budget", "graph_probability_budget", "hybrid_plain_budget",
    "hybrid_graph_budget", "information_gain_budget", "combined_raw", "combined_calibrated",
)
# Prespecified paired contrasts. Report negatives and ties as well as wins.
CONTRASTS = (
    ("stop_vs_native", "semantic_independent_stop", "semantic_native"),
    ("remove_stop", "semantic_budget", "semantic_native"),
    ("separate_stop_vs_full_budget", "semantic_independent_stop", "semantic_budget"),
    ("calibrated_stop", "semantic_independent_stop", "semantic_independent_stop_raw"),
    ("hybrid_vs_cues", "hybrid_cue_budget", "cues_budget"),
    ("hybrid_vs_moe", "hybrid_cue_budget", "semantic_budget"),
    ("reset_memory", "semantic_reset_budget", "semantic_budget"),
    ("domain_memory", "semantic_domain_memory_budget", "semantic_budget"),
    ("graph_specialization", "graph_probability_budget", "plain_probability_budget"),
    ("graph_hybrid", "hybrid_graph_budget", "hybrid_plain_budget"),
    ("information_gain", "information_gain_budget", "hybrid_graph_budget"),
    ("combined_calibration", "combined_calibrated", "combined_raw"),
    ("combined_vs_native", "combined_calibrated", "semantic_native"),
    ("combined_vs_cues", "combined_calibrated", "domain_cues"),
    ("combined_vs_adaptive", "combined_calibrated", "adaptive"),
    ("combined_vs_budget_graph", "combined_calibrated", "hybrid_graph_budget"),
)


def cases(domain, split, seed, per_family):
    # Generator IDs originally omit seed. Qualify IDs to make the different
    # populations auditable without changing the underlying observations.
    return tuple(replace(s, scenario_id=f"{seed}/{s.scenario_id}")
                 for s in generate_scenarios(domain, split, per_family=per_family, seed=seed))


def cue(domain, candidate):
    s, d, link, breadth, novelty, persist, quality, attr, recent, *_ = candidate.features
    if domain == "kingdoms":
        return .10*s+.18*d+.20*link+.07*breadth+.13*novelty+.15*persist+.05*quality+.12*attr
    return .08*s+.15*d+.20*link+.08*breadth+.09*novelty+.17*persist+.06*quality+.11*attr+.06*recent


def rank01(scores):
    """Average tied ranks, normalized to [0,1], no logit-scale assumption."""
    out = {}
    n = len(scores)
    for action, value in scores.items():
        less = sum(v < value for v in scores.values())
        equal = sum(v == value for v in scores.values())
        out[action] = (less + .5*(equal-1))/(n-1) if n > 1 else .5
    return out


def argmax(scores):
    return max(scores, key=lambda a: (scores[a], -a))


def memory_input(state, domain, mode):
    if state is None:
        return state
    if mode == "reset" or (mode == "domain" and domain == "kingdoms"):
        return None
    if mode == "domain":
        # Infil uses a bounded, recency-weighted GRU/TCN history. The existing
        # learned weights stay identical; this is a memory-routing experiment.
        recurrent, window = state
        return recurrent*.8, window[:, -3:]
    return state


def moe_scores(model, candidates, history, state, domain, memory):
    with torch.inference_mode():
        frame = observation_frame(candidates, history, True)
        frame = Frame(*(x.unsqueeze(0) for x in frame))
        scores, state = model(frame, 1, memory_input(state, domain, memory))
        legal = scores[0, :len(candidates)]
        if not torch.isfinite(legal).all():
            raise ValueError("nonfinite MoE scores")
        return {c.action_id: float(v) for c,v in zip(candidates, legal)}, state


def choose(policy, domain, model, auxiliary, forecast, candidates, history, state):
    """Decision interface intentionally receives only the public observation."""
    by_id = {c.action_id:c for c in candidates}
    probes = {a:c for a,c in by_id.items() if a not in (STOP, WAIT)}
    if not probes:
        return (WAIT if WAIT in by_id else STOP), state
    if policy == "plain_probability_guarded":
        pred = auxiliary.predict(domain, candidates, history)
        scores = pred["plain_calibrated"]
        if set(scores) != set(probes):
            raise ValueError("candidate score support differs from legal probes")
        # Require corroboration before stopping. A buffered arrival, a useful
        # individual probe or the separate opportunity head can each veto STOP.
        if WAIT in by_id:
            if max(cue(domain, c) for c in probes.values()) < FIXED_WAIT_CUE:
                return WAIT, state
        elif (pred["stop_calibrated"] < STOP_OPPORTUNITY
              and max(scores.values()) < GUARD_MAX_HIT):
            return STOP, state
        return argmax(scores), state
    raw_stop = policy in ("semantic_independent_stop_raw", "combined_raw")
    calibrated_stop = policy in ("semantic_independent_stop", "combined_calibrated")
    need_aux = raw_stop or calibrated_stop or "probability" in policy or policy in (
        "hybrid_plain_budget", "hybrid_graph_budget", "information_gain_budget")
    if need_aux:
        pred = auxiliary.predict(domain, candidates, history)
        if raw_stop and pred["stop_raw"] < STOP_OPPORTUNITY:
            return STOP, state
        if calibrated_stop and pred["stop_calibrated"] < STOP_OPPORTUNITY:
            return STOP, state
    if policy.startswith("semantic_") or policy.startswith("hybrid_") or policy in (
            "information_gain_budget", "combined_raw", "combined_calibrated"):
        memory = ("reset" if policy=="semantic_reset_budget" else "domain" if policy in (
            "semantic_domain_memory_budget","combined_raw","combined_calibrated") else "full")
        logits, state = moe_scores(model, candidates, history, state, domain, memory)
        if policy.startswith("semantic_"):
            # Same legal non-stop shortlist, same weights. The separate stop
            # head is the only difference between the independent-stop arms.
            return argmax({a:v for a,v in logits.items() if a!=STOP}), state
        neural = rank01({a:logits[a] for a in probes})

    # Fixed-budget ranking arms use the identical WAIT rule except the
    # information forecasting arms, which can additionally anticipate arrivals.
    cue_scores = {a:cue(domain,c) for a,c in probes.items()}
    wait_rule = WAIT in by_id and max(cue_scores.values()) < FIXED_WAIT_CUE
    if policy == "cues_budget":
        return (WAIT if wait_rule else argmax(cue_scores)), state
    if policy == "hybrid_cue_budget":
        fused = {a:MOE_WEIGHT*neural[a]+(1-MOE_WEIGHT)*cue_scores[a] for a in probes}
        return (WAIT if wait_rule else argmax(fused)), state
    if policy in ("plain_probability_budget","graph_probability_budget"):
        key = "plain_calibrated" if policy.startswith("plain") else "graph_calibrated"
        return (WAIT if wait_rule else argmax(pred[key])), state

    probability_key = "plain_calibrated" if policy=="hybrid_plain_budget" else (
        "graph_raw" if policy=="combined_raw" else "graph_calibrated")
    prob = pred[probability_key]
    if policy in ("hybrid_plain_budget","hybrid_graph_budget"):
        fused = {a:MOE_WEIGHT*neural[a]+(1-MOE_WEIGHT)*prob[a] for a in probes}
        return (WAIT if wait_rule else argmax(fused)), state
    if policy not in ("information_gain_budget","combined_raw","combined_calibrated"):
        raise ValueError(f"unknown policy {policy}")
    look = forecast.score(domain, candidates, history, prob)
    # Keep the hybrid base ranking. Reserve modest, fixed weight for
    # predicted next opportunity and expected peer entropy reduction.
    fused = {a:.85*(MOE_WEIGHT*neural[a]+(1-MOE_WEIGHT)*prob[a])
             + .10*look[a]["expected_next"]
             + .05*min(1.,look[a]["peer_information_gain"]) for a in probes}
    if WAIT in by_id:
        fused[WAIT] = .50*look[WAIT]["arrival_opportunity"] + .10*look[WAIT]["expected_next"]
    return argmax(fused), state


def run_policy(scenario, policy, original, semantic, auxiliary, forecast):
    if policy in ("original_moe","semantic_native","domain_cues","adaptive","systematic","random"):
        name = "semantic_trained_moe" if policy=="semantic_native" else policy
        return evaluate(scenario, name, original if policy=="original_moe" else semantic if policy=="semantic_native" else None)
    episode = scenario.new_episode()
    history, state, latency, decisions = [], None, [], []
    while not episode.done:
        candidates=episode.observe()
        start=time.process_time_ns()
        action,state=choose(policy,scenario.domain,semantic,auxiliary,forecast,candidates,history,state)
        latency.append((time.process_time_ns()-start)/1e6)
        if action not in {c.action_id for c in candidates}:
            raise ValueError("policy returned unavailable action")
        result=episode.step(action)
        history.append((action,bool(result.hit)))
        decisions.append({"action":action,"hit":bool(result.hit)})
    return {**episode.metrics(),"scenario_id":scenario.scenario_id,"family":scenario.family,
            "decisions":decisions,"decision_cpu_ms":latency}


def calibration_audit(suite, auxiliary):
    """Score the same systematic observation trajectory for every estimator.
    After trace construction, evaluator joins private labels to predictions;
    no truth is used to choose actions, select thresholds, or update models.
    """
    keys=("plain_raw","plain_calibrated","graph_raw","graph_calibrated","stop_raw","stop_calibrated")
    data={key:[] for key in keys}
    for scenario in suite:
        if scenario.split!="heldout":
            raise ValueError("calibration audit requires held-out scenarios")
        ep=scenario.new_episode()
        history, observed=[],[]
        while not ep.done:
            candidates=ep.observe()
            prediction=auxiliary.predict(scenario.domain,candidates,history)
            observed.append((ep.turn,tuple(a for a,_ in history if a not in (STOP,WAIT)),prediction))
            action=ep.control_action("systematic")
            result=ep.step(action)
            history.append((action,bool(result.hit)))
        # Audit only after episode is closed. Policy and fit functions never
        # see these labels on the held-out partition.
        target_by_id={item.action_id:item.target for item in scenario._items}
        for turn,checked,pred in observed:
            for key in keys[:4]:
                data[key].extend((float(p),int(target_by_id[a])) for a,p in pred[key].items())
            label=int(ep._feasible(turn,checked)>0)
            for key in keys[4:]:
                data[key].append((float(pred[key]),label))
    return {key:calibration_summary(values) for key,values in data.items()}


def compact(stats):
    return {k:v for k,v in stats.items() if k not in ("families","by_seed")}


def main():
    parser=argparse.ArgumentParser()
    for name in ("checkpoint","semantic-checkpoint","baseline-report","output"):
        parser.add_argument("--"+name,type=Path,required=True)
    parser.add_argument("--source",required=True)
    parser.add_argument("--confirm-stopping", action="store_true",
                        help="Run only the consensus stop comparison on fresh held-out seeds")
    args=parser.parse_args()
    seeds = CONFIRMATION_SEEDS if args.confirm_stopping else HELDOUT_SEEDS
    policies = GUARDED_POLICIES if args.confirm_stopping else POLICIES
    contrasts = GUARDED_CONTRASTS if args.confirm_stopping else CONTRASTS
    if len(args.source)!=40 or any(c not in "0123456789abcdef" for c in args.source):
        raise ValueError("expected full source SHA")
    args.output.mkdir(parents=True,exist_ok=True)
    torch.set_num_threads(1)
    torch.use_deterministic_algorithms(True)
    package_sha=sha256(args.checkpoint)
    semantic_sha=sha256(args.semantic_checkpoint)
    baseline_sha=sha256(args.baseline_report)
    baseline=json.loads(args.baseline_report.read_text())
    if (baseline["source_sha"]!=args.source or baseline["initial_checkpoint_sha256"]!=package_sha
        or baseline["training"]["semantic_trained_moe"]["checkpoint_sha256"]!=semantic_sha
        or not baseline["training"]["semantic_trained_moe"]["encoder_unchanged"]):
        raise ValueError("baseline report doesn't identify exact inputs")
    original=load_checkpoint(args.checkpoint,COMBINED_VARIANT).eval().requires_grad_(False)
    semantic=load_checkpoint(args.semantic_checkpoint,COMBINED_VARIANT).eval().requires_grad_(False)
    if original.head!="hybrid" or semantic.head!="hybrid":
        raise ValueError("expected hybrid checkpoints")
    for k,v in original.state_dict().items():
        if not k.startswith("scorer.") and not torch.equal(v,semantic.state_dict()[k]):
            raise ValueError("semantic encoder differs from original pack")
    train=[s for d in DOMAINS for s in cases(d,"train",AUX_TRAIN_SEED,TRAIN_PER_FAMILY)]
    calib=[s for d in DOMAINS for s in cases(d,"train",CALIB_SEED,CALIB_PER_FAMILY)]
    suite={d:[s for seed in seeds for s in cases(d,"heldout",seed,TEST_PER_FAMILY)]
           for d in DOMAINS}
    partitions=[train,calib,*suite.values()]
    ids=[{s.scenario_id for s in partition} for partition in partitions]
    if any(len(x)!=len(p) for x,p in zip(ids,partitions)) or sum(map(len,ids))!=len(set.union(*ids)):
        raise ValueError("split identities overlap")
    auxiliary,fit_report=fit_auxiliary(train,calib)
    forecaster,forecast_report=fit_forecast(train)
    raw,domains={},{}
    for domain in DOMAINS:
        scenarios=suite[domain]
        rows={name:[run_policy(s,name,original,semantic,auxiliary,forecaster) for s in scenarios] for name in policies}
        raw[domain]=rows
        domains[domain]={"heldout_cases":len(scenarios),
            "overall":{name:summary(rs) for name,rs in rows.items()},
            "families":{family:{name:summary([r for r in rs if r["family"]==family])
                                for name,rs in rows.items()} for family in FAMILIES[domain]},
            "by_seed":{str(seed):{name:summary([r for r in rs if r["scenario_id"].startswith(str(seed)+"/")])
                                  for name,rs in rows.items()} for seed in seeds},
            "paired_contrasts":{name:{"candidate":a,"baseline":b,**paired(rows[a],rows[b]),
                                      "action_delta":sum(r["actions"]-s["actions"] for r,s in zip(rows[a],rows[b])),
                                      "false_stop_delta":sum(r["false_stop"]-s["false_stop"] for r,s in zip(rows[a],rows[b]))}
                                for name,a,b in contrasts},
            "calibration":calibration_audit(scenarios,auxiliary)}
    if (sha256(args.checkpoint),sha256(args.semantic_checkpoint),sha256(args.baseline_report))!=(package_sha,semantic_sha,baseline_sha):
        raise ValueError("research mutated its baseline inputs")
    report={"source_sha":args.source,"initial_checkpoint_sha256":package_sha,
        "semantic_checkpoint_sha256":semantic_sha,"baseline_report_sha256":baseline_sha,
        "variant":COMBINED_VARIANT,"head":"hybrid","torch":str(torch.__version__),
        "train_seed":AUX_TRAIN_SEED,"calibration_seed":CALIB_SEED,"heldout_seeds":list(seeds),
        "training_cases":len(train),"calibration_cases":len(calib),
        "heldout_cases":sum(map(len,suite.values())),"stop_opportunity_threshold":STOP_OPPORTUNITY,
        "policy_contract":{"moe_weight":MOE_WEIGHT,"wait_cue_threshold":FIXED_WAIT_CUE,
            "domain_memory":"Kingdoms reset; Infil decay GRU by 0.8 and retain 3 TCN observations",
            "forecast":"0.85 hybrid + 0.10 next opportunity + 0.05 bounded peer entropy; wait .5 arrival + .1 next"},
        "auxiliary_training":fit_report,"forecast_training":forecast_report,
        "auxiliary_parameters":auxiliary.to_dict(),"forecast_parameters":forecaster.to_dict(),
        "domains":domains,"records":raw,
        "scope":"synthetic aggregate cue fixtures only; no production changes or live telemetry"}
    if args.confirm_stopping:
        report["policy_contract"] = {"guard_max_hit": GUARD_MAX_HIT,
            "opportunity_threshold": STOP_OPPORTUNITY, "wait_cue_threshold": FIXED_WAIT_CUE,
            "pending_arrival_veto": True}
    filename=args.output/("stopping-confirmation.json" if args.confirm_stopping else "two-lab-followup.json")
    filename.write_text(json.dumps(report,indent=2,allow_nan=False)+"\n")
    receipt={k:v for k,v in report.items() if k not in ("records","auxiliary_parameters","forecast_parameters","domains","auxiliary_training","forecast_training")}
    receipt["domains"]={d:compact(v) for d,v in domains.items()}
    receipt["report_sha256"]=sha256(filename)
    print("BBK_LAB_FOLLOWUP_RECEIPT "+json.dumps(receipt,separators=(",",":"),allow_nan=False))


if __name__=="__main__":
    main()
