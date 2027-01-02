"""Matched rank-only fits and a separate public STOP/WAIT gate.

All variants use the same pre-generated training observations and fixed update
budget, except the declared compute-matched single (3x updates). No held-out
outcome changes model weights, policy thresholds, or shift configuration.
"""
from dataclasses import dataclass
import cloud_telemetry
import hashlib
import math
import json
import random
import time

import torch
from torch.nn import functional as F

from features import MAX_ACTIONS
from labs_scenarios import DOMAINS, FEATURE_DIM, STOP, WAIT
from lab_decisions import shared_gate, null_aware_gate, cue, argmax
from lab_calibration import fit_auxiliary, fit_platt, calibration_summary, _sigmoid
from controlled_rank_protocol import (
    TRAIN_SEED, CALIBRATION_SEED, FRESH_SEED, SHIFT_SEED, SEALED_SHIFT_SEED, FIT_SEEDS,
    TRAIN_PER_FAMILY, CALIBRATION_PER_FAMILY, TEST_PER_FAMILY, EPOCHS,
    BATCH, FUSION_WEIGHT, UTILITY_WEIGHTS, cases, assert_disjoint, utility,
)
from two_labs_adapters import (
    CUE_AXES, INTERACTION_DIM, CalibratedSetAdapter, CalibratedSetEnsemble,
    prepare_step, _pack_batch, extract_backbone_logits, pairwise_rank_loss,
)

# Matched same-width same-parameter ablations. No model sees family/split/truth
# when making a decision; labels are joined only by training/evaluator code.
SPECS = {
    "standalone": (False, True, False),
    "moe": (True, True, False),
    "moe_no_interactions": (True, False, False),
    "moe_no_memory": (True, True, True),
}
MODES = ("fixed_work", "guarded", "null_aware")
CONTROLS = ("domain_cues", "adaptive", "plain_probability", "frozen_moe", "semantic_moe")
CONTRASTS = (
    ("moe", "standalone"), ("moe", "moe_no_interactions"),
    ("moe", "moe_no_memory"), ("moe", "moe_reset_inference"),
    ("ensemble", "moe"), ("ensemble", "single_3x"),
    ("moe", "domain_cues"), ("moe", "adaptive"), ("moe", "plain_probability"),
    ("ensemble", "domain_cues"), ("ensemble", "adaptive"), ("ensemble", "plain_probability"),
)


def probe_mask(feats, legal):
    return legal & (feats[..., 14] <= .5) & (feats[..., 15] <= .5)


def arm_features(feats, spec):
    backbone, interactions, _ = spec
    if backbone and interactions:
        return feats
    out = feats.clone()
    if not backbone:
        out[..., -2:] = 0.
    if not interactions:
        start = FEATURE_DIM + 2*CUE_AXES
        out[..., start:start+INTERACTION_DIM] = 0.
    return out


def training_trajectories(pop, frame_fn, backbone, *, seed=TRAIN_SEED):
    """Identical teacher and systematic/random traces for every ranker."""
    if not pop or any(s.split != "train" for s in pop):
        raise ValueError("rank training requires train-only episodes")
    rng = random.Random(seed)
    seqs, cache = [], {}
    for s in pop:
        for behavior in ("mixed_teacher", "systematic"):
            ep, history, seq = s.new_episode(), [], []
            while not ep.done:
                candidates = ep.observe()
                ids = [c.action_id for c in candidates]
                teacher = ep.oracle_action()
                feats, legal, fb = prepare_step(
                    candidates, history, frame_fn, backbone, cache=cache,
                    cache_key=(s.scenario_id, tuple(history))
                )
                mask = probe_mask(feats, legal)
                targets = torch.zeros(MAX_ACTIONS)
                # Full legal-probe supervision, train-only. STOP/WAIT are
                # neither rank targets nor members of the learned shortlist.
                for i, aid in enumerate(ids):
                    if aid not in (WAIT, STOP):
                        targets[i] = float(s._items[aid].target)
                teacher_idx = ids.index(teacher) if teacher not in (STOP, WAIT) else -1
                seq.append((feats, mask, fb, teacher_idx, mask, targets))
                if behavior == "systematic":
                    chosen = ep.control_action("systematic")
                else:
                    explore = [a for a in ids if a != STOP]
                    chosen = rng.choice(explore) if explore and rng.random()<.35 else teacher
                result = ep.step(chosen)
                history.append((chosen, bool(result.hit)))
            seqs.append(seq)
    return seqs


def fit_rank(trajectories, spec, seed, *, epochs=EPOCHS):
    torch.manual_seed(seed)
    model = CalibratedSetAdapter(use_backbone=spec[0])
    optimizer = torch.optim.AdamW(model.parameters(), lr=.003, weight_decay=.01)
    updates = observations = probe_labels = 0
    for epoch in range(epochs):
        order = list(range(len(trajectories)))
        random.Random(seed + epoch).shuffle(order)
        for start in range(0,len(order),BATCH):
            group = [trajectories[i] for i in order[start:start+BATCH]]
            feats, legal, fb, steps, labels, hm, ht = _pack_batch(group)
            feats = arm_features(feats, spec)
            action, hit, _ = model.raw_scores(feats, legal, fb, steps, reset_memory=spec[2])
            rank = (action + FUSION_WEIGHT*hit).masked_fill(~legal, -1e9)
            keep = labels >= 0
            ce = F.cross_entropy(rank[keep],labels[keep]) if keep.any() else rank.sum()*0.
            pw = pairwise_rank_loss(rank, legal, ht)
            bce = F.binary_cross_entropy_with_logits(hit[hm],ht[hm]) if hm.any() else hit.sum()*0.
            rank_bce = F.binary_cross_entropy_with_logits(rank[hm],ht[hm]) if hm.any() else rank.sum()*0.
            loss = .25*ce + .50*pw + .75*bce + .75*rank_bce
            optimizer.zero_grad(set_to_none=True)
            loss.backward()
            torch.nn.utils.clip_grad_norm_(model.parameters(),1.)
            optimizer.step()
            updates += 1
            observations += sum(map(len,group))
            probe_labels += int(hm.sum())
    return model.eval(), {"seed":seed,"epochs":epochs,"optimizer_steps":updates,
                          "seen_observations":observations,"seen_probe_labels":probe_labels,
                          "trainable_parameters":sum(p.numel() for p in model.parameters())}


def public_rank(model, spec, candidates, history, state, frame_fn, backbone,
                *, prepared=None):
    probes = [c.action_id for c in candidates if c.action_id not in (STOP,WAIT)]
    if prepared is None:
        prepared = prepare_step(candidates, history, frame_fn, backbone if spec[0] else None)
    feats, legal, fb = prepared
    feats = arm_features(feats, spec)
    legal = probe_mask(feats, legal)
    with torch.inference_mode():
        action, hit, next_state = model.raw_scores(
            feats.unsqueeze(0),legal.unsqueeze(0),fb.unsqueeze(0),1,
            None if spec[2] else state,reset_memory=spec[2]
        )
        scores = (action + FUSION_WEIGHT*hit)[0,:len(candidates)]
        result = {c.action_id:float(v) for c,v in zip(candidates,scores,strict=True)
                  if c.action_id not in (STOP,WAIT)}
    if set(result) != set(probes) or not all(math.isfinite(v) for v in result.values()):
        raise ValueError("invalid probe-only score support")
    return result,next_state


@dataclass(frozen=True)
class TracePanel:
    split: str
    records: tuple


def systematic_traces(pop, frame_fn, backbone):
    """Fixed observation trajectory independent of every tested model.

    Truth is attached only by this evaluator, never used to choose actions.
    Calibration callers require train-only; held-out callers only evaluate.
    """
    pop=tuple(pop)
    splits={s.split for s in pop}
    if len(splits)!=1 or not splits.issubset({"train","heldout"}):
        raise ValueError("trace panel requires one nonempty split")
    traces=[]
    for s in pop:
        ep, history, trace = s.new_episode(), [], []
        while not ep.done:
            candidates=ep.observe()
            prepared=prepare_step(candidates,history,frame_fn,backbone)
            labels={c.action_id:int(s._items[c.action_id].target) for c in candidates
                    if c.action_id not in (STOP,WAIT)}
            trace.append((candidates,tuple(history),prepared,labels))
            action=ep.control_action("systematic")
            result=ep.step(action)
            history.append((action,bool(result.hit)))
        traces.append((s.domain,trace))
    return TracePanel(pop[0].split,tuple(traces))


def trace_logits(model, spec, traces, frame_fn, backbone):
    rows = {d:[] for d in DOMAINS}
    for domain,trace in traces.records:
        state=None
        for candidates,history,prepared,labels in trace:
            scores,state=public_rank(model,spec,candidates,history,state,frame_fn,backbone,prepared=prepared)
            rows[domain].extend((scores[a],y) for a,y in labels.items())
    return rows


def fit_hit_calibrator(model,spec,cal,frame_fn,backbone):
    if cal.split != "train":
        raise ValueError("hit calibration requires reserved train-only traces")
    rows=trace_logits(model,spec,cal,frame_fn,backbone)
    params={d:fit_platt(rows[d]) for d in DOMAINS}
    return params, calibration_metrics(rows,params)


def calibration_metrics(rows, params):
    out={}
    for d in DOMAINS:
        a,b=params[d]
        out[d]={"slope":a,"intercept":b,
                "raw":calibration_summary((_sigmoid(z),y) for z,y in rows[d]),
                "calibrated":calibration_summary((_sigmoid(a*z+b),y) for z,y in rows[d])}
    return out


def control_rank(name,domain,candidates,history,frame_fn,backbone,semantic,auxiliary):
    probes=[c for c in candidates if c.action_id not in (STOP,WAIT)]
    if name in ("domain_cues","adaptive"):
        return {c.action_id:cue(domain,c,adaptive=name=="adaptive") for c in probes}
    if name=="plain_probability":
        return auxiliary.predict(domain,candidates,history)["plain_calibrated"]
    model=backbone if name=="frozen_moe" else semantic
    scores=extract_backbone_logits(model,frame_fn(candidates,history,True))
    return {c.action_id:float(v) for c,v in zip(candidates,scores[:len(candidates)],strict=True)
            if c.action_id not in (STOP,WAIT)}


def rollout(s, name, mode, frame_fn, backbone, semantic, auxiliary, model=None, spec=None):
    ep,history,state,latency,decisions=s.new_episode(),[],None,[],[]
    while not ep.done:
        candidates=ep.observe()
        start=time.process_time_ns()
        # Independent gate always runs first and never receives ranker scores.
        # Rank state is still advanced on WAIT to preserve causal history.
        if mode == "null_aware":
            gate = null_aware_gate(s.domain, candidates, history, auxiliary)
        else:
            gate = shared_gate(s.domain, candidates, history, auxiliary, fixed_work=mode == "fixed_work")
        if model is None:
            scores=control_rank(name,s.domain,candidates,history,frame_fn,backbone,semantic,auxiliary)
        else:
            scores,state=public_rank(model,spec,candidates,history,state,frame_fn,backbone)
        action=gate if gate is not None else argmax(scores)
        latency.append((time.process_time_ns()-start)/1e6)
        if action not in {c.action_id for c in candidates}:
            raise ValueError("invalid rank/gate action")
        result=ep.step(action)
        if cloud_telemetry.enabled():
            basis = "Threshold" if gate is not None else (
                "Objective" if name in ("domain_cues", "adaptive") else "Neural")
            cloud_telemetry.lab(s.domain, candidates, action, scores, basis=basis)
        history.append((action,bool(result.hit)))
        decisions.append({"action":action,"hit":bool(result.hit),"gate":"rank" if gate is None else
                          "wait" if gate==WAIT else "stop"})
    row={**ep.metrics(),"scenario_id":s.scenario_id,"family":s.family,"budget":s.budget,
         "decisions":decisions,"decision_cpu_ms":latency}
    row["utility"]=utility(row)
    if mode=="fixed_work" and row["work"]!=s.budget:
        raise ValueError("fixed-work protocol did not exhaust budget")
    return row


def summarize(rows, summary):
    return {**summary(rows),"utility":sum(r["utility"] for r in rows)}


def comparisons(arms, summary, paired):
    return {"overall":{n:summarize(r,summary) for n,r in arms.items()},
            "families":{family:{n:summarize([row for row in r if row["family"]==family],summary)
                                for n,r in arms.items()}
                        for family in sorted({r["family"] for r in next(iter(arms.values()))})},
            "paired":{a+"_vs_"+b:{**paired(arms[a],arms[b]),
                                "utility_delta":sum(r["utility"]-s["utility"] for r,s in zip(arms[a],arms[b],strict=True)),
                                "work_delta":sum(r["work"]-s["work"] for r,s in zip(arms[a],arms[b],strict=True))}
                      for a,b in CONTRASTS}}


def gate_comparisons(guarded_arms, null_aware_arms, paired):
    """Compare null_aware_gate against shared_gate with each ranker held frozen."""
    out = {}
    for name in guarded_arms:
        a = null_aware_arms[name]
        b = guarded_arms[name]
        out[name] = {
            **paired(a, b),
            "utility_delta": sum(r["utility"] - s["utility"] for r, s in zip(a, b, strict=True)),
            "work_delta": sum(r["work"] - s["work"] for r, s in zip(a, b, strict=True)),
            "false_stops_delta": sum(int(r["false_stop"]) - int(s["false_stop"]) for r, s in zip(a, b, strict=True)),
            "null_no_probe_delta": sum(int(r["null_no_probe"]) - int(s["null_no_probe"]) for r, s in zip(a, b, strict=True)),
        }
    return out


def run_controlled(args, backbone, semantic, frame_fn, summary, paired, evaluate,
                   checkpoint_digest):
    start=time.monotonic()
    train=cases("train",TRAIN_SEED,TRAIN_PER_FAMILY)
    calibrate=cases("train",CALIBRATION_SEED,CALIBRATION_PER_FAMILY)
    fresh=cases("heldout",FRESH_SEED,TEST_PER_FAMILY)
    shifted=cases("heldout",SHIFT_SEED,TEST_PER_FAMILY,shifted=True)
    sealed_shift=cases("heldout",SEALED_SHIFT_SEED,TEST_PER_FAMILY,shifted=True)
    populations=dict(zip(("train","calibration","fresh","shifted","sealed_shift"),
                         assert_disjoint(train,calibrate,fresh,shifted,sealed_shift),strict=True))
    frozen={k:v.clone() for k,v in backbone.state_dict().items()}
    auxiliary,aux_report=fit_auxiliary(train,calibrate)
    train_traces=training_trajectories(train,frame_fn,backbone)
    cal_trace=systematic_traces(calibrate,frame_fn,backbone)
    panels={"fresh":fresh,"shifted":shifted,"sealed_shift":sealed_shift}
    audit_traces={label:systematic_traces(pop,frame_fn,backbone) for label,pop in panels.items()}
    controls={}
    for label,pop in panels.items():
        controls[label]={}
        for d in DOMAINS:
            subset=[s for s in pop if s.domain==d]
            controls[label][d]={}
            for mode in MODES:
                controls[label][d][mode]={name:[rollout(s,name,mode,frame_fn,backbone,semantic,auxiliary)
                                                     for s in subset] for name in CONTROLS}
            # Native policies are budget-adaptive context, not matched-work evidence.
            controls[label][d]["native"]={}
            for name,model in (("domain_cues",None),("adaptive",None),("systematic",None),
                               ("random",None),("semantic_trained_moe",semantic)):
                rows=[evaluate(s,name,model,backbone=backbone) for s in subset]
                for row in rows:
                    row["utility"]=utility(row)
                controls[label][d]["native"][name]=rows
    report={"source_sha":args.source,"initial_checkpoint_sha256":checkpoint_digest,
            "scope":"synthetic research only; no live or native qualification",
            "populations":populations,"population_parameters":{"train_seed":TRAIN_SEED,
                "calibration_seed":CALIBRATION_SEED,"fresh_seed":FRESH_SEED,"shift_seed":SHIFT_SEED,
                "sealed_shift_seed":SEALED_SHIFT_SEED,
                "train_per_family":TRAIN_PER_FAMILY,"calibration_per_family":CALIBRATION_PER_FAMILY,
                "test_per_family":TEST_PER_FAMILY},
            "shift":"all cues + N(0,.10) clipped, quality*.70, attribution*.80, half pending arrivals +1",
            "utility_weights":UTILITY_WEIGHTS,"fit_seeds":FIT_SEEDS,
            "gate":"shared (#226 guarded opportunity + plain probability) vs null_aware (contrast null-episode head + active-episode floor); shared fixed WAIT",
            "calibration_note":"monotone calibration of deployed pooled ranking score; gate uses independent auxiliary, calibration cannot change rank order",
            "rank_loss":"0.25 probe-only CE + 0.50 multi-positive pairwise RankNet + 0.75 hit BCE + 0.75 calibrated rank BCE; no STOP/WAIT target",
            "fusion_weight":FUSION_WEIGHT,"rank_specs":{n:{"frozen_backbone":v[0],"interactions":v[1],"reset_memory":v[2]} for n,v in SPECS.items()},
            "training_observations":sum(map(len,train_traces)),
            "training_trajectories":len(train_traces),"auxiliary":aux_report,
            "controls":controls,"fits":[]}
    for seed in FIT_SEEDS:
        models={}; specs=dict(SPECS); training={}
        for name,spec in specs.items():
            models[name],training[name]=fit_rank(train_traces,spec,seed)
        members=[models["moe"]]; member_stats=[training["moe"]]
        for i in (1,2):
            member,stats=fit_rank(train_traces,SPECS["moe"],seed+100*i)
            members.append(member); member_stats.append(stats)
        models["ensemble"]=CalibratedSetEnsemble(members).eval()
        specs["ensemble"]=SPECS["moe"]
        training["ensemble"]={"members":member_stats,
            "optimizer_steps":sum(x["optimizer_steps"] for x in member_stats),
            "seen_observations":sum(x["seen_observations"] for x in member_stats),
            "seen_probe_labels":sum(x["seen_probe_labels"] for x in member_stats),
            "trainable_parameters":sum(x["trainable_parameters"] for x in member_stats)}
        models["single_3x"],training["single_3x"]=fit_rank(train_traces,SPECS["moe"],seed,epochs=3*EPOCHS)
        specs["single_3x"]=SPECS["moe"]
        for key in ("optimizer_steps","seen_observations","seen_probe_labels"):
            if training["single_3x"][key]!=training["ensemble"][key]:
                raise ValueError("unmatched compute control")
            if len({training[name][key] for name in SPECS})!=1:
                raise ValueError("unmatched rank fit budgets")
        models["moe_reset_inference"]=models["moe"]
        specs["moe_reset_inference"]=SPECS["moe_no_memory"]
        training["moe_reset_inference"]={"same_checkpoint_as":"moe","optimizer_steps":0}
        calibrations={}
        for name,model in models.items():
            if name!="moe_reset_inference":
                checkpoint=args.output/f"two-labs-rank-{seed}-{name}.pt"
                torch.save(model.state_dict(),checkpoint)
                training[name]["checkpoint_sha256"]=hashlib.sha256(checkpoint.read_bytes()).hexdigest()
            params,cal_metrics=fit_hit_calibrator(model,specs[name],cal_trace,frame_fn,backbone)
            calibrations[name]={"calibration":cal_metrics,
                "audits":{label:calibration_metrics(trace_logits(model,specs[name],trace,frame_fn,backbone),params)
                          for label,trace in audit_traces.items()}}
        fit={"fit_seed":seed,"training":training,"calibration":calibrations,"panels":{}}
        for label,pop in panels.items():
            fit["panels"][label]={}
            for d in DOMAINS:
                subset=[s for s in pop if s.domain==d]
                fit["panels"][label][d]={}
                arms_by_mode={}
                for mode in MODES:
                    learned={n:[rollout(s,n,mode,frame_fn,backbone,semantic,auxiliary,m,specs[n])
                                for s in subset] for n,m in models.items()}
                    all_arms={**controls[label][d][mode],**learned}
                    arms_by_mode[mode]=all_arms
                    fit["panels"][label][d][mode]={**comparisons(all_arms,summary,paired),"records":learned}
                fit["panels"][label][d]["gate_null_aware_vs_guarded"]=gate_comparisons(
                    arms_by_mode["guarded"],arms_by_mode["null_aware"],paired)
                fit["panels"][label][d]["native"]={n:summarize(rows,summary) for n,rows in controls[label][d]["native"].items()}
        report["fits"].append(fit)
    if any(not torch.equal(frozen[k],v) for k,v in backbone.state_dict().items()):
        raise ValueError("frozen backbone changed")
    report["encoder_unchanged"]=True
    report["seconds"]=time.monotonic()-start
    path=args.output/"two-labs-controlled.json"
    path.write_text(json.dumps(report,indent=2,allow_nan=False)+"\n")
    metric_keys=("episodes","hits","targets","feasible_targets","feasible_recall","work",
                 "false_probes","waits","false_stops","null_episodes","null_no_probe","utility","p95_cpu_ms")
    receipt={"source_sha":args.source,"report_sha256":hashlib.sha256(path.read_bytes()).hexdigest(),
             "initial_checkpoint_sha256":checkpoint_digest,"fit_seeds":FIT_SEEDS,
             "seconds":report["seconds"],"scope":report["scope"]}
    print("BBK_TWO_LABS_CONTROLLED_RECEIPT "+json.dumps(receipt,separators=(",",":"),allow_nan=False))
    for fit in report["fits"]:
        for label,domains in fit["panels"].items():
            for d,results in domains.items():
                panel={mode:{name:{k:scores[k] for k in metric_keys}
                             for name,scores in results[mode]["overall"].items()}
                       for mode in MODES}
                print("BBK_TWO_LABS_CONTROLLED_PANEL "+json.dumps(
                    {"fit_seed":fit["fit_seed"],"panel":label,"domain":d,"metrics":panel},
                    separators=(",",":"),allow_nan=False))
