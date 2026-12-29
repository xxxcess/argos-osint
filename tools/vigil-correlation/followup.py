"""Focused follow-up: confidence among candidate links, frozen auxiliary heads.

Train the finalists on the original training seeds, calibrate on a new independent
cohort and evaluate two additional shifted cohorts per coverage profile. This is
a separate analysis; the test data from the original comparison are not reused.
"""
import argparse
import json
import time
from pathlib import Path

import numpy as np
import torch
from torch.nn import functional as nf

import run as core
import scenarios as s
from guard_report import false_link_statistics
from models import Model

CAL=850201
TEST=(860301,870401)
ARMS=('A','D','D_match','E','F')
TARGET=.05

def calibrate_candidates(out,data):
    z=out['logits']
    margin=z[:,core.LINK]-np.max(np.delete(z,core.LINK,axis=1),axis=1)
    eligible=(data['y']!=core.LINK)&data['guard']
    assert eligible.any()
    cut=max(0.,float(np.quantile(margin[eligible],1-TARGET,method='higher')))
    pred=core.resolve(z,data,cut)
    rate=float(np.mean(pred[eligible]==core.LINK))
    assert rate<=TARGET+1e-8
    return cut,rate,int(eligible.sum())

def frozen_heads(model,training,seed):
    torch.manual_seed(seed+777777)
    final=Model('E',s.F,s.R,s.N,s.T,hidden=model.hidden)
    missing,unexpected=final.load_state_dict(model.state_dict(),strict=False)
    assert not unexpected and all(n.startswith(('domain_head.','evidence_head.')) for n in missing)
    # Never change the frozen evidence encoder, GRU, attention or primary
    # classification head while fitting auxiliary event/domain outputs.
    for name,p in final.named_parameters():
        p.requires_grad_(name.startswith(('domain_head.','evidence_head.')))
    trainable=[p for p in final.parameters() if p.requires_grad]
    before={k:v.detach().clone() for k,v in final.state_dict().items() if not k.startswith(('domain_head.','evidence_head.'))}
    dat=core.tensors(training)
    valid=training['present']
    pos=float(training['evidence'][valid].sum())
    neg=int(valid.sum())-pos
    weight=torch.tensor(float(min(12,max(1,neg/max(1,pos)))))
    rng=np.random.default_rng(seed+841000)
    optimizer=torch.optim.AdamW(trainable,lr=.005,weight_decay=.01)
    total_head_updates=3*((len(training['y'])+core.BATCH-1)//core.BATCH)
    scheduler=torch.optim.lr_scheduler.CosineAnnealingLR(optimizer,T_max=max(1,total_head_updates),eta_min=.0003)
    updates=0
    t=time.perf_counter()
    final.train()
    for _ in range(3):
        order=rng.permutation(len(training['y']))
        for i in range(0,len(order),core.BATCH):
            idx=torch.from_numpy(order[i:i+core.BATCH])
            pm=dat['present'][idx].bool(); dm=dat['domain_mask'][idx].bool()
            pred=final(dat['x'][idx],dat['adj'][idx],pm)
            d=nf.binary_cross_entropy_with_logits(pred['domains'],dat['domains'][idx].float(),reduction='none')
            e=nf.binary_cross_entropy_with_logits(pred['evidence'],dat['evidence'][idx].float(),pos_weight=weight,reduction='none')
            loss=.30*d[dm].sum()/dm.sum().clamp_min(1)+.20*e[pm].sum()/pm.sum().clamp_min(1)
            assert torch.isfinite(loss)
            optimizer.zero_grad(set_to_none=True);loss.backward()
            torch.nn.utils.clip_grad_norm_(trainable,5.,error_if_nonfinite=True)
            optimizer.step();scheduler.step();updates+=1
    for k,v in before.items():
        torch.testing.assert_close(final.state_dict()[k],v,atol=0,rtol=0)
    return final,dict(width=model.hidden,parameters=core.count(final),weight_bytes=core.count(final)*4,
                      head_trainable=sum(p.numel() for p in trainable),head_updates=updates,
                      head_seconds=round(time.perf_counter()-t,3))

def baseline_threshold(cal):
    best=(-1.,-1.,-1.); threshold=None
    for a in (.75,.9,1.02,1.16,1.3,1.45):
        for b in (.75,.9,1.02,1.16,1.3,1.45):
            pred=core.predict(None,cal,(a,b));cut,f,_=calibrate_candidates(pred,cal)
            q=core.summaries(core.confusion(cal['y'],core.resolve(pred['logits'],cal,cut)))
            key=(q['macro_f1'],-f,-abs(a-1.02)-abs(b-1.02))
            if key>best:best=key;threshold=(a,b)
    return threshold

def slim(r):
    return {k:v for k,v in r.items() if k in ('n','calibrated_confusion','raw_confusion','guard_eligible','guard_eligible_negatives','candidate_false_links','unsupported_raw_links','unsupported_calibrated_links','latent_linked','latent_linked_label_uncertain','aux_domains','aux_evidence')}

def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--seed',type=int,choices=core.SEEDS,required=True)
    p.add_argument('--output',type=Path,required=True)
    a=p.parse_args()
    torch.set_num_threads(1);torch.set_num_interop_threads(1);torch.use_deterministic_algorithms(True)
    print('MODEL_SMOKE',core.smoke_test(),flush=True)
    train=core.make('mixed',100000+a.seed,6144,False)
    cal=core.make('mixed',CAL,2048,False)
    tests={f"{profile}/shift{i+1}":core.make(profile,seed+137*s.PROFILES.index(profile),512,True)
           for profile in s.PROFILES for i,seed in enumerate(TEST)}
    hashes={'train':core.digest(train),'cal':core.digest(cal),**{k:core.digest(v) for k,v in tests.items()}}
    print('FOLLOW_DATA '+json.dumps(hashes),flush=True)
    a.output.parent.mkdir(parents=True,exist_ok=True)
    rows=[];kept=None
    for arm in ARMS:
        limits=None
        if arm=='A':
            model=None;meta=dict(parameters=0,width=0,updates=0);limits=baseline_threshold(cal)
        elif arm=='F':
            model,meta=frozen_heads(kept,train,a.seed)
            # Validate that the independently trained outputs never change
            # primary predictions, even on wholly missing or delayed streams.
            for data in [cal,*tests.values()]:
                np.testing.assert_array_equal(core.predict(kept,data)['logits'],core.predict(model,data)['logits'])
        else:
            model,meta=core.train(arm,a.seed,train,10)
            if arm=='D':kept=model
        out=core.predict(model,cal,limits)
        cut,cal_fpr,candidates=calibrate_candidates(out,cal)
        old_cut,old_fpr=core.calibrate(out,cal)
        prof={k:slim(core.evaluate(model,v,cut,limits)) for k,v in tests.items()}
        prior_cut={k:slim(core.evaluate(model,v,old_cut,limits))['calibrated_confusion'] for k,v in tests.items()}
        total=np.sum([v['calibrated_confusion'] for v in prof.values()],axis=0)
        previous=np.sum(list(prior_cut.values()),axis=0)
        pooled_candidates = false_link_statistics(list(prof.values()))
        per_profile = {
            profile: false_link_statistics([value for key, value in prof.items() if key.startswith(profile + '/')])
            for profile in s.PROFILES
        }
        row=dict(arm=arm,seed=a.seed,cut=cut,cal_candidate_fpr=cal_fpr,cal_candidate_negatives=candidates,
                 pooled_cut=old_cut,pooled_cal_fpr=old_fpr,
                 aggregate=core.summaries(total),aggregate_pooled_cut=core.summaries(previous),
                 candidate_false_link=pooled_candidates['rate'], candidate_false_links_by_profile=per_profile,
                 fitted_weights_sha256=core.model_fingerprint(model),
                 profiles=prof,pooled_cut_confusions=prior_cut,
                 latency=core.latency(model,tests['complete/shift1'],limits),rule_thresholds=limits,**meta)
        rows.append(row)
        a.output.write_text(json.dumps({'classes':list(s.CLASSES),'data_hashes':hashes,'rows':rows,'provenance':core.provenance()},indent=2,allow_nan=False)+'\n')
        print('FINALIST '+json.dumps(row,separators=(',',':'),allow_nan=False),flush=True)
    print('COMPLETE_FINALISTS',a.seed,len(rows),flush=True)
if __name__=='__main__':
    main()
