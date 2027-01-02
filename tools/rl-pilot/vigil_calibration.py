"""Follow-up to the first RL pilot: diagnose the wait-only policy.

A single alert per synthetic session. Calibrate the alert margin on new benign
sessions and evaluate on two different shifted test seeds. Reward evaluation
always uses the original environment, regardless of the training reward profile.
"""
import argparse
import copy
import json
from pathlib import Path
import time
import train_rl as core
import numpy as np
from vigil_env import Vigil

PROFILES={"discounted":(.96,6),"undiscounted":(1.,6),"higher_miss_cost":(1.,10)}
CAL_SEED=124401
TEST_SEEDS=(125401,126401)
TARGET_FPR=.05

def scores(model, env):
    x,m=env.reset()
    h=np.zeros((env.n,core.WIDTH),np.float32)
    margins=[]
    for _ in range(env.horizon):
        q,h=model.online(x,h,m)
        margins.append(q[:,1:].max(1)-q[:,0])
        x,m,_,_,_=env.step(np.zeros(env.n,dtype=np.int64))
    return np.max(margins,axis=0)

def threshold(model):
    e=Vigil(CAL_SEED,1536,test=True)
    margin=scores(model,e)
    benign=margin[e.kind==0]
    # strict > cutoff; higher order statistic conservatively targets 5% of
    # benign sessions, not per-window false positives.
    cut=float(np.quantile(benign,1-TARGET_FPR,method="higher"))
    return cut,float((benign>cut).mean()),int(len(benign))

def evaluate(model,seed,cut):
    e=Vigil(seed,768,test=True)
    x,m=e.reset()
    h=np.zeros((e.n,core.WIDTH),np.float32)
    for _ in range(e.horizon):
        q,h=model.online(x,h,m)
        if cut is None:
            act=core.greedy(q,m)
        else:
            diff=q[:,1:].max(1)-q[:,0]
            act=np.where(m[:,1:].any(1)&(diff>cut),q[:,1:].argmax(1)+1,0)
        x,m,_,_,_=e.step(act)
    return {**e.metrics(), "cohort_seed": seed, "cohort_sha256": core.cohort_fingerprint(e)}

def fit(arm,seed,rounds,profile):
    core.GAMMA,miss_cost=PROFILES[profile]
    e=Vigil(seed,core.BATCH,False)
    model=core.Policy(e.obs_dim,e.n_actions,arm in ("supervised","recurrent_dqn","hybrid"),seed,total_steps=rounds*core.UPDATES)
    target=copy.deepcopy(model)
    rng=np.random.default_rng(10000+seed)
    replay=[];steps=0;exposure=0
    start=time.monotonic()
    for i in range(rounds):
        if arm=="hybrid" and i==rounds//4:
            model.reset_optimizer()
            target.p={k:v.copy() for k,v in model.p.items()}
        env=Vigil(seed*100000+i,core.BATCH,False)
        warm=i<4
        epsilon=1. if warm else float(.65-(.65-.08)*(i-4)/max(1,rounds-5))
        episode,_=core.rollout(env,model,rng,epsilon,expert_probability=.40 if warm else 0)
        exposure+=int(episode["active"].sum())
        # Privileged simulator reward only, final window of a completely
        # missed anomaly. Never feed labels into model observations.
        missed=(env.kind!=0)&(env.alert_step<0)
        episode["r"][:,-1]-=(miss_cost-6)*missed
        replay.append(episode)
        if len(replay)>core.MAX_REPLAY:replay.pop(0)
        kind="supervised" if arm.startswith("supervised") or (arm=="hybrid" and i<rounds//4) else "q"
        for _ in range(core.UPDATES):
            core.tune(model,target,core.batch(replay,rng),kind,step_idx=steps);steps+=1
            core.polyak_update(target,model)
    assert all(np.isfinite(v).all() for v in model.p.values())
    cut,fpr,n_benign=threshold(model)
    return dict(profile=profile,arm=arm,seed=seed,gamma=core.GAMMA,training_miss_cost=miss_cost,
                train_episodes=rounds*core.BATCH,gradient_updates=steps,transitions=exposure,
                calibration_threshold=cut,calibration_fpr=fpr,calibration_benign=n_benign,
                greedy=[evaluate(model,s,None) for s in TEST_SEEDS],
                calibrated=[evaluate(model,s,cut) for s in TEST_SEEDS],
                elapsed_seconds=round(time.monotonic()-start,3))

def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--profile",choices=tuple(PROFILES),required=True)
    p.add_argument("--rounds",type=int,default=80)
    p.add_argument("--seeds",type=int,choices=range(1,6),default=5)
    p.add_argument("--output",type=Path,required=True)
    a=p.parse_args()
    a.output.parent.mkdir(parents=True,exist_ok=True)
    rows=[]
    for seed in core.FIT_SEEDS[:a.seeds]:
        for arm in core.ARMS:
            row=fit(arm,seed,a.rounds,a.profile)
            rows.append(row)
            print("FOLLOWUP "+json.dumps(row,sort_keys=True,allow_nan=False),flush=True)
            a.output.write_text(json.dumps(rows,indent=2,allow_nan=False)+"\n")
    print("COMPLETE",a.profile,len(rows),flush=True)
if __name__=="__main__":main()
