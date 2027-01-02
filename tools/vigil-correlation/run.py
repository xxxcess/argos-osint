"""Hosted CPU experiment. All inputs synthetic; no host monitoring or remediation."""
import os
os.environ["OMP_NUM_THREADS"]="1"
os.environ["MKL_NUM_THREADS"]="1"
os.environ["OPENBLAS_NUM_THREADS"]="1"
import argparse
import hashlib
import json
import platform
import time
from pathlib import Path

import numpy as np
import torch
from torch.nn import functional as nf

import scenarios as s
from models import Model, smoke_test

SEEDS=(31,47,59,71,89)
ARMS=("A","B","C","D","E","B_match","C_match","D_match")
LINK=s.CLASSES.index("linked")
UNKNOWN=s.CLASSES.index("uncertain")
NCLASS=len(s.CLASSES)
CAL_SEED=750201
SHIFT_SEEDS=(760301,770401)
NOMINAL_SEED=780501
TARGET_FALSE_LINK=.05
WIDTH=24
BATCH=128
DEFAULT_TRAIN=6144
DEFAULT_EPOCHS=10
DEFAULT_CAL=2048
DEFAULT_TEST=512

def count(model):
    return sum(p.numel() for p in model.parameters())

def parameters(arm,width):
    return count(Model(arm,s.F,s.R,s.N,s.T,hidden=width))

def configuration(arm):
    base=arm[0]
    if arm=="A":
        return 0,0
    if not arm.endswith("_match"):
        return WIDTH,parameters(base,WIDTH)
    target=parameters("E",WIDTH)
    width=min(range(WIDTH,65),key=lambda k:abs(parameters(base,k)-target))
    return width,parameters(base,width)

def make(profile,seed,n,shift):
    data=s.generate(seed,n,profile=profile,shift=shift)
    assert data['x'].shape==(n,s.T,s.N,s.F)
    assert data['adj'].shape==(n,s.T,s.R,s.N,s.N)
    assert data['present'].shape==(n,s.T,s.N)
    assert data['y'].shape==(n,) and data['guard'].shape==(n,)
    assert data['domains'].shape==data['domain_mask'].shape==(n,2)
    assert data['evidence'].shape==data['present'].shape
    assert np.isfinite(data['x']).all() and np.isfinite(data['adj']).all()
    assert not np.any(data['evidence'][~data['present']])
    # A labelled supported link must satisfy the visible-evidence contract.
    assert not np.any((data['y']==LINK)&~data['guard'])
    return data

def digest(data):
    hash=hashlib.sha256()
    for k in ('x','adj','present','y','domains','domain_mask','evidence','guard','latent'):
        hash.update(np.ascontiguousarray(data[k]).view(np.uint8))
    return hash.hexdigest()

def tensors(data):
    return {k:torch.from_numpy(v) for k,v in data.items() if isinstance(v,np.ndarray) and v.dtype.kind in 'bifu'}

def train(arm,seed,training,epochs):
    width,params=configuration(arm)
    torch.manual_seed(seed)
    model=Model(arm[0],s.F,s.R,s.N,s.T,hidden=width)
    assert params==count(model)
    dt=tensors(training)
    n=len(training['y'])
    freq=np.bincount(training['y'],minlength=NCLASS)
    assert (freq>0).all(),freq
    # Shared inverse square-root class weights. No validation/test labels here.
    weights=1/np.sqrt(freq.astype(np.float64))
    weights=torch.tensor(weights/weights.mean(),dtype=torch.float32)
    em=training['present']
    pos=float(training['evidence'][em].sum())
    neg=int(em.sum())-pos
    positive_weight=torch.tensor(float(min(12,max(1,neg/max(1,pos)))),dtype=torch.float32)
    rng=np.random.default_rng(seed+831000)
    optimizer=torch.optim.AdamW(model.parameters(),lr=.005,weight_decay=.01)
    total_updates=epochs*((n+BATCH-1)//BATCH)
    scheduler=torch.optim.lr_scheduler.CosineAnnealingLR(optimizer,T_max=max(1,total_updates),eta_min=.0003)
    swa_epochs=min(3,epochs)
    swa_state=None
    swa_n=0
    updates=0
    begun=time.perf_counter()
    losses=[]
    model.train()
    for ep in range(epochs):
        epoch=[]
        order=rng.permutation(n)
        for i in range(0,n,BATCH):
            ids=torch.from_numpy(order[i:i+BATCH])
            mask=dt['present'][ids]
            out=model(dt['x'][ids],dt['adj'][ids],mask)
            primary=nf.cross_entropy(out['logits'],dt['y'][ids].long(),weight=weights,label_smoothing=.03)
            loss=primary
            if arm=="E":
                dm=dt['domain_mask'][ids].bool()
                domain=nf.binary_cross_entropy_with_logits(out['domains'],dt['domains'][ids].float(),reduction="none")
                domain=domain[dm].sum()/dm.sum().clamp_min(1)
                ev=nf.binary_cross_entropy_with_logits(out['evidence'],dt['evidence'][ids].float(),pos_weight=positive_weight,reduction="none")
                ev=ev[mask].sum()/mask.sum().clamp_min(1)
                loss=loss+.30*domain+.20*ev
            assert torch.isfinite(loss)
            optimizer.zero_grad(set_to_none=True)
            loss.backward()
            torch.nn.utils.clip_grad_norm_(model.parameters(),5.,error_if_nonfinite=True)
            optimizer.step()
            scheduler.step()
            updates+=1
            epoch.append(float(primary.detach()))
        losses.append(round(float(np.mean(epoch)),5))
        if swa_epochs>0 and ep>=epochs-swa_epochs:
            if swa_state is None:
                swa_state={k:v.detach().clone() for k,v in model.state_dict().items()}
                swa_n=1
            else:
                swa_n+=1
                for k,v in model.state_dict().items():
                    swa_state[k]+=(v.detach()-swa_state[k])/swa_n
    if swa_state is not None:
        model.load_state_dict(swa_state)
    return model,dict(width=width,parameters=params,weight_bytes=params*4,train_seconds=round(time.perf_counter()-begun,3),updates=updates,train_primary_loss=losses)

@torch.inference_mode()
def predict(model,data,thresholds=None):
    if model is None:
        z=np.asarray(s.deterministic_scores(data,thresholds),np.float32)
        assert z.shape==(len(data['y']),NCLASS) and np.isfinite(z).all()
        limits=np.asarray(s.DEFAULT_THRESHOLDS if thresholds is None else thresholds)
        scores=np.where(data['present'][..., :2],s.frame_score(data['x']),-100.)
        second=np.sort(scores,axis=1)[:,-2,:]
        # Auxiliary baseline predictions are useful even when cross-domain
        # resolution must be unknown. Convert the distance to threshold to
        # a signed score instead of asserting any missing channel is quiet.
        return {'logits':z,'domains':second-limits}
    model.eval()
    result={}
    x=torch.from_numpy(data['x'])
    a=torch.from_numpy(data['adj'])
    m=torch.from_numpy(data['present'])
    for i in range(0,len(x),BATCH):
        out=model(x[i:i+BATCH],a[i:i+BATCH],m[i:i+BATCH])
        for k,v in out.items():
            result.setdefault(k,[]).append(v.cpu().numpy())
    result={k:np.concatenate(v,axis=0) for k,v in result.items()}
    assert all(np.isfinite(v).all() for v in result.values())
    return result

def decode(logits,guard,cut=None):
    raw=logits.argmax(axis=1)
    score=logits[:,LINK]-np.max(np.delete(logits,LINK,axis=1),axis=1)
    if cut is None:
        return raw
    prediction=raw.copy()
    # When a model asserts an unsupported association, withhold that assertion.
    prediction[(raw==LINK)&(~guard|(score<=cut))]=UNKNOWN
    return prediction


def resolve(logits, data, cut):
    """Apply the coverage boundary separately from model class scores."""
    prediction = decode(logits, data['guard'], cut)
    both_streams = data['present'][..., :2].any(axis=1).all(axis=1)
    prediction[~both_streams] = UNKNOWN
    return prediction

def calibrate(out,data):
    z=out['logits']
    margin=z[:,LINK]-np.max(np.delete(z,LINK,axis=1),axis=1)
    neg=data['y']!=LINK
    # Negatives with no guard cannot produce a linked finding. Include them
    # in the false-link denominator, using a finite sentinel for quantiles.
    scores=np.where(data['guard'][neg],margin[neg],-1e10)
    assert len(scores)>0
    cut=max(0.,float(np.quantile(scores,1-TARGET_FALSE_LINK,method='higher')))
    pred=resolve(z,data,cut)
    rate=float(np.mean(pred[neg]==LINK))
    assert rate<=TARGET_FALSE_LINK+1e-8,(cut,rate)
    return cut,rate

def confusion(y,pred):
    return np.bincount(y*NCLASS+pred,minlength=NCLASS*NCLASS).reshape(NCLASS,NCLASS)

def ratio(a,b):
    return float(a/max(1,b))

def summaries(c):
    support=c.sum(axis=1)
    predicted=c.sum(axis=0)
    tp=np.diag(c)
    f1=2*tp/np.maximum(1,support+predicted)
    included=support>0
    return dict(accuracy=ratio(tp.sum(),c.sum()),macro_f1=float(np.mean(f1[included])) if included.any() else 0.,
        linked_recall=ratio(tp[LINK],support[LINK]),
        linked_precision=ratio(tp[LINK],predicted[LINK]),
        false_link_rate=ratio(predicted[LINK]-tp[LINK],c.sum()-support[LINK]),
        uncertain_recall=ratio(tp[UNKNOWN],support[UNKNOWN]),
        uncertain_precision=ratio(tp[UNKNOWN],predicted[UNKNOWN]),
        confident_when_uncertain=ratio(support[UNKNOWN]-tp[UNKNOWN],support[UNKNOWN]),
        per_class_f1={k:float(v) for k,v in zip(s.CLASSES,f1)},
        support={k:int(v) for k,v in zip(s.CLASSES,support)})

def binary(y,p,m):
    y=np.asarray(y,bool)[m]
    p=np.asarray(p,bool)[m]
    tp=int((y&p).sum());fp=int((~y&p).sum());fn=int((y&~p).sum())
    return {'tp':tp,'fp':fp,'fn':fn,'total':int(len(y)),'f1':ratio(2*tp,2*tp+fp+fn),'precision':ratio(tp,tp+fp),'recall':ratio(tp,tp+fn)}

def evaluate(model,data,cut,thresholds=None):
    out=predict(model,data,thresholds)
    z=out['logits']; y=data['y']; guard=data['guard']
    raw=decode(z,guard); guarded=resolve(z,data,cut)
    assert not np.any((guarded==LINK)&~guard)
    a=confusion(y,raw);b=confusion(y,guarded)
    row={'n':len(y),'raw':summaries(a),'calibrated':summaries(b),'raw_confusion':a.tolist(),'calibrated_confusion':b.tolist(),
         'unsupported_raw_links':int(np.sum((raw==LINK)&~guard)),
         'unsupported_calibrated_links':int(np.sum((guarded==LINK)&~guard)),
         'guard_eligible':int(guard.sum()),
         'guard_eligible_negatives':int(np.sum(guard & (y!=LINK))),
         'candidate_false_links':int(np.sum((guarded==LINK) & (y!=LINK))),
         'latent_linked':int(np.sum(data['latent']==LINK)),
         'latent_linked_label_uncertain':int(np.sum((data['latent']==LINK)&(y==UNKNOWN)))}
    if 'domains' in out:
        row['aux_domains']={name:binary(data['domains'][:,i],out['domains'][:,i]>0,data['domain_mask'][:,i]) for i,name in enumerate(['file','network'])}
        if 'evidence' in out:
            row['aux_evidence']=binary(data['evidence'],out['evidence']>0,data['present'])
    return row

def latency(model,data,thresholds=None):
    n=min(96,len(data['y']))
    # Identical per-session timing boundary, including preconstructed-array
    # conversion and primary score computation. Excludes graph building/I/O.
    def call(i):
        small={k:v[i:i+1] for k,v in data.items() if isinstance(v,np.ndarray)}
        predict(model,small,thresholds)
    for i in range(min(8,n)):
        call(i)
    t=[]
    for i in range(n):
        start=time.perf_counter_ns();call(i)
        t.append((time.perf_counter_ns()-start)/1e6)
    return {'n':n,'p50_ms':round(float(np.median(t)),4),'p95_ms':round(float(np.quantile(t,.95)),4)}


def model_fingerprint(model):
    if model is None:
        return None
    fingerprint = hashlib.sha256()
    for name, value in sorted(model.state_dict().items()):
        array = value.detach().cpu().numpy()
        fingerprint.update(json.dumps([name, array.dtype.str, array.shape]).encode('utf-8'))
        fingerprint.update(array.tobytes())
    return fingerprint.hexdigest()


def provenance():
    return {
        'evidence_scope': 'synthetic_pilot',
        'python': platform.python_version(),
        'numpy': np.__version__,
        'torch': torch.__version__,
        'script_sha256': {
            entry.name: hashlib.sha256(entry.read_bytes()).hexdigest()
            for entry in sorted(Path(__file__).parent.glob('*.py'))
        },
    }

def run(args):
    torch.set_num_threads(1);torch.set_num_interop_threads(1)
    torch.use_deterministic_algorithms(True)
    print("MODEL_SMOKE",smoke_test(),flush=True)
    print("ENV",platform.python_version(),torch.__version__,np.__version__,str(platform.processor()),flush=True)
    train_seed=100000+args.seed
    training=make('mixed',train_seed,args.train,False)
    cal=make('mixed',CAL_SEED,args.cal,False)
    tests={}
    for profile in s.PROFILES:
        for i,seed in enumerate(SHIFT_SEEDS):
            tests[f"{profile}/shift{i+1}"]=make(profile,seed+137*s.PROFILES.index(profile),args.test,True)
    tests['nominal/mixed']=make('mixed',NOMINAL_SEED,args.test,False)
    data_hashes={'train':digest(training),'cal':digest(cal),**{k:digest(v) for k,v in tests.items()}}
    print("DATA "+json.dumps({'seed':args.seed,'hashes':data_hashes,'train_counts':np.bincount(training['y'],minlength=NCLASS).tolist()}),flush=True)
    args.output.parent.mkdir(parents=True,exist_ok=True)
    rows=[]
    for arm in args.arms.split(','):
        assert arm in ARMS
        if arm=='A':
            model=None
            meta=dict(width=0,parameters=0,weight_bytes=0,train_seconds=0.,updates=0,train_primary_loss=[])
        else:
            model,meta=train(arm,args.seed,training,args.epochs)
        thresholds=None
        if arm=='A':
            best=(-1.,-1.,-1.)
            # Calibrate the transparent comparator on the same reserved cohort.
            for a in (.75,.9,1.02,1.16,1.3,1.45):
                for b in (.75,.9,1.02,1.16,1.3,1.45):
                    pred=predict(None,cal,(a,b)); c,f=calibrate(pred,cal)
                    cm=confusion(cal['y'],resolve(pred['logits'],cal,c))
                    key=(summaries(cm)['macro_f1'],-f,-abs(a-1.02)-abs(b-1.02))
                    if key>best:
                        best=key;thresholds=(a,b)
        cal_out=predict(model,cal,thresholds)
        cut,cal_fpr=calibrate(cal_out,cal)
        results={key:evaluate(model,val,cut,thresholds) for key,val in tests.items()}
        shifted={key:r for key,r in results.items() if '/shift' in key}
        raw=np.sum([r['raw_confusion'] for r in shifted.values()],axis=0)
        guarded=np.sum([r['calibrated_confusion'] for r in shifted.values()],axis=0)
        row=dict(arm=arm,seed=args.seed,train_episodes=args.train if model is not None else 0,
                 epochs=args.epochs if model is not None else 0,train_fit_seed=train_seed,
                 fitted_weights_sha256=model_fingerprint(model),
                 cal_cut=cut,cal_false_link=cal_fpr,rule_thresholds=thresholds,
                 aggregate_raw=summaries(raw),aggregate=summaries(guarded),
                 aggregate_raw_confusion=raw.tolist(),aggregate_confusion=guarded.tolist(),
                 latency=latency(model,tests['nominal/mixed'],thresholds),profiles=results,**meta)
        rows.append(row)
        args.output.write_text(json.dumps({'classes':list(s.CLASSES),'data_hashes':data_hashes,'rows':rows,'provenance':provenance()},indent=2,allow_nan=False)+'\n')
        # Compact durable result plus detailed JSON for independent reproductions.
        small={k:v for k,v in row.items() if k!='profiles'}
        small['profiles']={key:{k:v for k,v in r.items() if k in ('n','raw_confusion','calibrated_confusion','unsupported_raw_links','unsupported_calibrated_links','guard_eligible','latent_linked','latent_linked_label_uncertain','aux_domains','aux_evidence')} for key,r in results.items()}
        print('CORRELATION '+json.dumps(small,separators=(',',':'),allow_nan=False),flush=True)
    assert len(rows)==len(args.arms.split(','))
    print('COMPLETE',args.seed,len(rows),flush=True)

def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--seed',type=int,choices=SEEDS,required=True)
    p.add_argument('--train',type=int,default=DEFAULT_TRAIN)
    p.add_argument('--epochs',type=int,default=DEFAULT_EPOCHS)
    p.add_argument('--cal',type=int,default=DEFAULT_CAL)
    p.add_argument('--test',type=int,default=DEFAULT_TEST)
    p.add_argument('--arms',default=','.join(ARMS))
    p.add_argument('--output',type=Path,required=True)
    args=p.parse_args()
    arms = args.arms.split(',')
    if len(set(arms)) != len(arms) or not set(arms) <= set(ARMS):
        p.error('--arms must contain distinct supported comparison arms')
    if not (1 <= args.train <= 50_000 and 1 <= args.epochs <= 100
            and 2 <= args.cal <= 10_000 and 2 <= args.test <= 5_000):
        p.error('training and evaluation sizes must be positive and within the pilot bounds')
    run(args)
if __name__=='__main__':
    main()
