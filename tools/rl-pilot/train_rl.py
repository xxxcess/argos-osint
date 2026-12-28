"""Matched-budget supervised and deep Q-learning pilot (offline-safe simulations).

Each fit sees the same seeded episode schedule, equal rollout and gradient budgets.
No production checkpoints, runtime permissions, user data, or response actions.
"""
import os
for key in ("OPENBLAS_NUM_THREADS", "OMP_NUM_THREADS", "MKL_NUM_THREADS"):
    os.environ[key] = "1"
import argparse
import copy
import hashlib
import json
import time
from pathlib import Path
import numpy as np

ARMS = ("supervised_mlp", "supervised", "dqn", "recurrent_dqn", "hybrid")
GAMMA = 0.96
WIDTH = 32
BATCH = 64
UPDATES = 4
FIT_SEEDS = (31, 47, 59, 71, 89)
TEST_COHORTS = (("nominal", 70701, False), ("shift_a", 80801, True), ("shift_b", 90901, True))


def fingerprint(arrays):
    """Identify the actual numerical cohort or fitted weights without exporting it."""
    digest = hashlib.sha256()
    for name, raw in sorted(arrays.items()):
        data = np.asarray(raw)
        data = np.ascontiguousarray(data.astype(data.dtype.newbyteorder("<"), copy=False))
        header = json.dumps([name, data.dtype.str, list(data.shape)]).encode("utf-8")
        digest.update(len(header).to_bytes(4, "big"))
        digest.update(header)
        digest.update(data.tobytes())
    return digest.hexdigest()


def cohort_fingerprint(env):
    names = (
        ("coarse", "detail", "truth", "cost", "initial_budget")
        if hasattr(env, "initial_budget")
        else ("frames", "kind", "onset", "coverage")
    )
    return fingerprint({name: getattr(env, name) for name in names})

class Policy:
    """Parameter-matched tanh MLP or simple causal recurrent neural network.

    Feed-forward x->h1->h2->q; recurrent h[t]=tanh(x[t] Wx+h[t-1] Wh+b).
    Both use the same number of weight matrices, scalar hidden width and output.
    """

    def __init__(self, dim, actions, recurrent, seed):
        self.recurrent = recurrent
        r = np.random.default_rng(seed)
        def weight(i, j):
            return r.normal(0, np.sqrt(2 / (i + j)), (i,j)).astype(np.float32)
        self.p = dict(w = weight(dim, WIDTH), v = weight(WIDTH, WIDTH),
                      o = weight(WIDTH, actions), b = np.zeros(WIDTH,np.float32),
                      c = np.zeros(actions,np.float32))
        if not recurrent:
            self.p["e"] = np.zeros(WIDTH,np.float32)
        self.m = {k: np.zeros_like(v) for k,v in self.p.items()}
        self.s = {k: np.zeros_like(v) for k,v in self.p.items()}
        self.i = 0

    def forward(self, x):
        p = self.p
        if self.recurrent:
            hist = np.zeros((*x.shape[:2], WIDTH), np.float32)
            prev = np.zeros((x.shape[0],WIDTH),np.float32)
            inp = x @ p["w"] + p["b"]
            for t in range(x.shape[1]):
                prev=np.tanh(inp[:,t]+prev@p["v"])
                hist[:,t]=prev
            return hist @ p["o"] + p["c"], hist
        a=np.tanh(x @ p["w"]+p["b"])
        h=np.tanh(a @ p["v"]+p["e"])
        return h @ p["o"]+p["c"], (a,h)

    def online(self, x, previous):
        p=self.p
        if self.recurrent:
            h=np.tanh(x @ p["w"]+previous @ p["v"]+p["b"])
        else:
            a=np.tanh(x @ p["w"]+p["b"])
            h=np.tanh(a @ p["v"]+p["e"])
        return h @ p["o"]+p["c"], h

    def update(self, x, cache, delta):
        p=self.p
        g={k:np.zeros_like(v) for k,v in p.items()}
        if self.recurrent:
            h=cache
        else:
            a,h=cache
        def flat(a): return a.reshape(-1,a.shape[-1])
        g["o"]=flat(h).T @ flat(delta)
        g["c"]=delta.sum(axis=(0,1))
        dh=delta @ p["o"].T
        if self.recurrent:
            back=np.zeros_like(h[:,0])
            for t in range(x.shape[1]-1,-1,-1):
                dz=(dh[:,t]+back)*(1-h[:,t]**2)
                g["w"]+=x[:,t].T@dz
                if t:
                    g["v"]+=h[:,t-1].T@dz
                g["b"]+=dz.sum(0)
                back=dz@p["v"].T
        else:
            dz=dh*(1-h*h)
            g["v"]=flat(a).T@flat(dz)
            g["e"]=dz.sum(axis=(0,1))
            da=(dz@p["v"].T)*(1-a*a)
            g["w"]=flat(x).T@flat(da)
            g["b"]=da.sum(axis=(0,1))
        # Gradient clipping and Adam, identical across arms.
        norm=np.sqrt(sum(np.square(v).sum() for v in g.values()))
        factor=min(1.,5./max(float(norm),1e-8))
        self.i+=1
        for k in p:
            v=g[k]*factor
            self.m[k]=.9*self.m[k]+.1*v
            self.s[k]=.999*self.s[k]+.001*v*v
            p[k]-=.002*(self.m[k]/(1-.9**self.i))/(np.sqrt(self.s[k]/(1-.999**self.i))+1e-8)

def greedy(q, mask):
    if not mask.any(axis=-1).all():
        raise ValueError("empty action mask")
    return np.where(mask,q,-1e9).argmax(-1)

def rollout(env, model, rng, epsilon=0., expert_probability=0., labels=True):
    x,m=env.reset()
    cohort = cohort_fingerprint(env) if not labels else None
    x=np.asarray(x,dtype=np.float32);m=np.asarray(m,dtype=bool)
    n=len(x)
    h=np.zeros((n,WIDTH),np.float32)
    done=np.zeros(n,dtype=bool)
    data={k:[] for k in ("x","mask","a","oracle","r","done","active")}
    data["x"].append(x.copy());data["mask"].append(m.copy())
    for _ in range(env.horizon):
        active=~done
        q,h=model.online(x,h)
        act=greedy(q,m)
        if labels:
            oracle=np.asarray(env.oracle_action(),dtype=np.int64)
            assert oracle.shape==(n,) and m[np.arange(n),oracle].all()
        else:
            oracle=act
        if epsilon>0:
            rnd=greedy(rng.uniform(size=m.shape),m)
            act=np.where(rng.random(n)<epsilon,rnd,act)
        if expert_probability:
            act=np.where(rng.random(n)<expert_probability,oracle,act)
        assert m[np.arange(n),act].all()
        xx,mm,r,d,_info=env.step(act)
        xx=np.asarray(xx,dtype=np.float32);mm=np.asarray(mm,dtype=bool)
        d=np.asarray(d,dtype=bool);r=np.asarray(r,dtype=np.float32)
        assert not (done&~d).any()
        assert np.isfinite(xx).all() and np.isfinite(r).all()
        assert (r[done]==0).all()
        for k,v in (("a",act),("oracle",oracle),("r",r),("done",d),("active",active),("x",xx),("mask",mm)):
            data[k].append(v.copy())
        x,m,done=xx,mm,d
    assert done.all(), "environment did not end by horizon"
    metrics = env.metrics()
    if cohort is not None:
        metrics["cohort_sha256"] = cohort
    return {k:np.stack(v,axis=1) for k,v in data.items()}, metrics

def batch(replay,rng):
    # whole causal episodes; no cross-session recurrent state
    samples=[]
    for _ in range(4):
        data=replay[int(rng.integers(len(replay)))]
        idx=rng.integers(data["a"].shape[0],size=BATCH//4)
        samples.append({k:v[idx] for k,v in data.items()})
    return {k:np.concatenate([s[k] for s in samples],axis=0) for k in samples[0]}

def tune(model,target,b,kind,miss_diagnostic=None):
    x=b["x"]
    q,cache=model.forward(x)
    qc=q[:,:-1]
    active=b["active"]
    norm=max(1,int(active.sum()))
    delta=np.zeros_like(q)
    rows=np.arange(len(x))[:,None]; ts=np.arange(qc.shape[1])[None,:]
    if kind=="supervised":
        # Mask unavailable choices and imitate the simulator's oracle.
        logits=np.where(b["mask"][:,:-1],qc,-1e9)
        logits=logits-logits.max(axis=-1,keepdims=True)
        prob=np.exp(logits)
        prob/=prob.sum(axis=-1,keepdims=True)
        prob[rows,ts,b["oracle"]]-=1
        delta[:,:-1]=prob*active[...,None]/norm
    else:
        # Double DQN: select legal next action with online model, evaluate
        # it with a lagged target network. Treat episode terminal as absorbing.
        nxt=greedy(q[:,1:],b["mask"][:,1:])
        qt,_=target.forward(x)
        objective=b["r"]+GAMMA*(~b["done"])*qt[:,1:][rows,ts,nxt]
        err=qc[rows,ts,b["a"]]-objective
        # Huber loss derivative. Record whether the patrol cost ablation can
        # actually change the sampled gradient, without changing the optimizer.
        if miss_diagnostic is not None:
            miss_cost, counts = miss_diagnostic
            missed = (active[:,-1] & b["done"][:,-1] & (b["a"][:,-1] == 0)
                      & np.isclose(b["r"][:,-1], -miss_cost - .02))
            error_at_six = err[missed,-1] - (miss_cost - 6)
            error_at_ten = error_at_six + 4
            counts["sampled_terminal_misses"] += int(missed.sum())
            counts["same_clipped_gradient"] += int(np.sum(
                np.clip(error_at_six,-1,1) == np.clip(error_at_ten,-1,1)))
            counts["positive_clipped_at_six"] += int(np.sum(error_at_six >= 1))
        delta[rows,ts,b["a"]]=np.clip(err,-1,1)*active/norm
    model.update(x,cache,delta)

def make(task,seed,n,test):
    if task=="workstation":
        from workstation_env import Workstation
        return Workstation(seed,n,test=test)
    from vigil_env import Vigil
    return Vigil(seed,n,test=test)

def train(task,arm,seed,rounds):
    env=make(task,seed, BATCH,False)
    x,m=env.reset()
    model=Policy(x.shape[-1],m.shape[-1],arm in ("supervised","recurrent_dqn","hybrid"),seed)
    target=copy.deepcopy(model)
    rng=np.random.default_rng(10000+seed)
    replay=[]
    start=time.monotonic()
    steps=0
    exposure=0
    for i in range(rounds):
        env=make(task,seed*100000+i,BATCH,False)
        # First four rounds collect identical oracle/random behavior across arms.
        # Thereafter every policy explores its own actions at the same epsilon.
        warm=i<4
        epsilon=1. if warm else float(.65-(.65-.08)*(i-4)/max(1,rounds-5))
        episode,_=rollout(env,model,rng,epsilon,expert_probability=.40 if warm else 0)
        exposure+=int(episode["active"].sum())
        replay.append(episode)
        if len(replay)>32:replay.pop(0)
        kind="supervised" if arm.startswith("supervised") or (arm=="hybrid" and i<rounds//4) else "q"
        for _ in range(UPDATES):
            tune(model,target,batch(replay,rng),kind)
            steps+=1
            if steps%12==0:target.p={k:v.copy() for k,v in model.p.items()}
    tests={}
    for name,ev_seed,shift in TEST_COHORTS:
        # The exact same held-out cohorts are used by every fit; no teacher calls.
        _,metrics=rollout(make(task,ev_seed,512,shift),model,np.random.default_rng(3),labels=False)
        tests[name]=metrics
    assert all(np.isfinite(v).all() for v in model.p.values())
    return dict(task=task,arm=arm,seed=seed,train_episodes=rounds*BATCH,active_transitions=exposure,
                gradient_updates=steps,parameters=sum(v.size for v in model.p.values()),
                elapsed_seconds=round(time.monotonic()-start,3),tests=tests,
                fitted_weights_sha256=fingerprint(model.p), train_seed_start=seed*100000,
                test_cohort_seeds={name: cohort_seed for name, cohort_seed, _ in TEST_COHORTS},
                numpy_version=np.__version__, evidence_scope="synthetic_pilot")

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--task",choices=["workstation","vigil"],required=True)
    parser.add_argument("--rounds",type=int,default=56)
    parser.add_argument("--seeds",type=int,default=5,choices=range(1,6))
    parser.add_argument("--arms",nargs="+",choices=ARMS,default=list(ARMS))
    parser.add_argument("--output",type=Path,required=True)
    args=parser.parse_args()
    if not 1 <= args.rounds <= 1_000:
        parser.error("--rounds must be between 1 and 1000")
    if len(set(args.arms)) != len(args.arms):
        parser.error("--arms must be unique")
    args.output.parent.mkdir(parents=True,exist_ok=True)
    # Write results incrementally so completed fits are auditable.
    rows=[]
    for seed in FIT_SEEDS[:args.seeds]:
        for arm in args.arms:
            row=train(args.task,arm,seed,args.rounds)
            rows.append(row)
            print("RESULT "+json.dumps(row,sort_keys=True,allow_nan=False),flush=True)
            args.output.write_text(json.dumps(rows,indent=2,allow_nan=False)+"\n")
    print("COMPLETE",args.task,len(rows),flush=True)

if __name__=="__main__":
    main()
