"""Explore at the session level so simulated alerts don't truncate all histories."""
import argparse
import copy
import json
from pathlib import Path
import time
import train_rl as core
import vigil_calibration as cal
from vigil_env import Vigil
import numpy as np

def patrol_rollout(env,model,rng,epsilon,warm):
    x,m=env.reset()
    n=len(x);h=np.zeros((n,core.WIDTH),np.float32);done=np.zeros(n,bool)
    # Exploration is per-session, with a random alert time/type or no alert.
    # The schedule is sampled without access to anomaly type or onset.
    teacher=(rng.random(n)<.4) if warm else np.zeros(n,bool)
    explore=(rng.random(n)<epsilon)&~teacher
    alert_at=rng.integers(0,env.horizon,n)
    alert_at=np.where(rng.random(n)<.35,env.horizon,alert_at)
    alert_type=rng.integers(1,env.n_actions,n)
    data={k:[] for k in ("x","mask","a","oracle","r","done","active")}
    data["x"].append(x.copy());data["mask"].append(m.copy())
    for t in range(env.horizon):
        active=~done
        q,h=model.online(x,h,m)
        a=core.greedy(q,m)
        oracle=env.oracle_action()
        a=np.where(explore,np.where(t==alert_at,alert_type,0),a)
        a=np.where(teacher,oracle,a)
        a=np.where(done,0,a)
        assert m[np.arange(n),a].all()
        xx,mm,r,d,_=env.step(a)
        assert not (done&~d).any() and (r[done]==0).all()
        for k,v in (("a",a),("oracle",oracle),("r",r),("done",d),("active",active),("x",xx),("mask",mm)):
            data[k].append(v.copy())
        x,m,done=xx,mm,d
    assert done.all()
    return {k:np.stack(v,axis=1) for k,v in data.items()}

def fit(arm,seed,rounds,profile):
    core.GAMMA=1.
    miss_cost=6 if profile=="patrol" else 10
    e=Vigil(seed,core.BATCH,False)
    model=core.Policy(e.obs_dim,e.n_actions,arm in ("supervised","recurrent_dqn","hybrid"),seed,total_steps=rounds*core.UPDATES)
    target=copy.deepcopy(model)
    rng=np.random.default_rng(10000+seed)
    replay=[];steps=0;exposure=0;full=0;after_onset=0
    diagnostic=dict(sampled_terminal_misses=0,same_clipped_gradient=0,positive_clipped_at_six=0)
    start=time.monotonic()
    for i in range(rounds):
        if arm=="hybrid" and i==rounds//4:
            model.reset_optimizer()
            target.p={k:v.copy() for k,v in model.p.items()}
        env=Vigil(seed*100000+i,core.BATCH,False)
        warm=i<4
        epsilon=1. if warm else float(.65-(.65-.08)*(i-4)/max(1,rounds-5))
        episode=patrol_rollout(env,model,rng,epsilon,warm)
        exposure+=int(episode["active"].sum())
        full+=int(episode["active"][:,-1].sum())
        after_onset+=int((episode["active"]&(env.kind[:,None]!=0)&(np.arange(env.horizon)[None,:]>=env.onset[:,None])).sum())
        missed=(env.kind!=0)&(env.alert_step<0)
        episode["r"][:,-1]-=(miss_cost-6)*missed
        replay.append(episode)
        if len(replay)>core.MAX_REPLAY:replay.pop(0)
        kind="supervised" if arm.startswith("supervised") or (arm=="hybrid" and i<rounds//4) else "q"
        for _ in range(core.UPDATES):
            core.tune(model,target,core.batch(replay,rng),kind,(miss_cost,diagnostic),step_idx=steps);steps+=1
            core.polyak_update(target,model)
    assert all(np.isfinite(v).all() for v in model.p.values())
    cut,fpr,n_benign=cal.threshold(model)
    return dict(profile=profile,arm=arm,seed=seed,gamma=core.GAMMA,training_miss_cost=miss_cost,
                train_episodes=rounds*core.BATCH,gradient_updates=steps,transitions=exposure,
                evidence_scope="synthetic_pilot", fitted_weights_sha256=core.fingerprint(model.p),
                train_seed_start=seed*100000, calibration_seed=cal.CAL_SEED,
                numpy_version=np.__version__, reward_gradient_diagnostic=diagnostic,
                full_horizon_episodes=full,post_onset_transitions=after_onset,
                calibration_threshold=cut,calibration_fpr=fpr,calibration_benign=n_benign,
                greedy=[cal.evaluate(model,s,None) for s in cal.TEST_SEEDS],
                calibrated=[cal.evaluate(model,s,cut) for s in cal.TEST_SEEDS],
                fresh_calibrated=[cal.evaluate(model,s,cut) for s in (127401,128401)],
                elapsed_seconds=round(time.monotonic()-start,3))

def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--profile",choices=["patrol","patrol_higher_miss"],required=True)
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
            print("PATROL "+json.dumps(row,sort_keys=True,allow_nan=False),flush=True)
            a.output.write_text(json.dumps(rows,indent=2,allow_nan=False)+"\n")
    print("COMPLETE",a.profile,len(rows),flush=True)
if __name__=="__main__":main()
