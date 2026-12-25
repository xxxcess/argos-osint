"""Aggregate five paired seeds; validate exact coverage before comparing models."""
import argparse
import json
from pathlib import Path
import numpy as np
import scenarios as s
from guard_report import false_link_statistics
SEEDS=(31,47,59,71,89)
ARMS=('A','B','C','D','E','B_match','C_match','D_match')
LINK=s.CLASSES.index('linked')
UNKNOWN=s.CLASSES.index('uncertain')

def ratio(a,b):
    return float(a/max(1,b))
def stats(c):
    c=np.asarray(c)
    sup=c.sum(1);prd=c.sum(0);tp=np.diag(c);f=2*tp/np.maximum(1,sup+prd)
    return dict(accuracy=ratio(tp.sum(),c.sum()),macro_f1=float(np.mean(f[sup>0])),
                linked_recall=ratio(tp[LINK],sup[LINK]),linked_precision=ratio(tp[LINK],prd[LINK]),
                false_link_rate=ratio(prd[LINK]-tp[LINK],c.sum()-sup[LINK]),uncertain_recall=ratio(tp[UNKNOWN],sup[UNKNOWN]),
                confident_when_uncertain=ratio(sup[UNKNOWN]-tp[UNKNOWN],sup[UNKNOWN]))
def averaged(rows):
    return {k:float(np.mean([r[k] for r in rows])) for k in rows[0]}
def main():
    parser=argparse.ArgumentParser()
    parser.add_argument('directory',type=Path);parser.add_argument('--output',type=Path,required=True)
    args=parser.parse_args()
    sources=sorted(args.directory.rglob('seed-*.json'))
    assert len(sources)==5,sources
    contents=[json.loads(p.read_text()) for p in sources]
    assert all(c['classes']==list(s.CLASSES) for c in contents)
    hashes=[c['data_hashes'] for c in contents]
    assert all({k:v for k,v in h.items() if k!='train'}=={k:v for k,v in hashes[0].items() if k!='train'} for h in hashes)
    assert len({h['train'] for h in hashes})==5
    rows=[r for c in contents for r in c['rows']]
    assert {(r['seed'],r['arm']) for r in rows}=={(seed,arm) for seed in SEEDS for arm in ARMS}
    assert len(rows)==40
    assert all(r['cal_false_link']<=.05 for r in rows)
    assert all(len(r['profiles'])==2*len(s.PROFILES)+1 for r in rows)
    assert all(all(p['unsupported_calibrated_links']==0 for p in r['profiles'].values()) for r in rows)
    results={}
    for arm in ARMS:
        rr=sorted([r for r in rows if r['arm']==arm],key=lambda r:r['seed'])
        if arm!='A':
            assert all(r['train_episodes']==6144 and r['epochs']==10 and r['updates']==480 for r in rr)
        profiles={}
        for profile in s.PROFILES:
            def selected(r):return [v for k,v in r['profiles'].items() if k.startswith(profile+'/shift')]
            rc=[np.sum([p['calibrated_confusion'] for p in selected(r)],axis=0) for r in rr]
            raw=[np.sum([p['raw_confusion'] for p in selected(r)],axis=0) for r in rr]
            candidate_stats = [{**false_link_statistics(selected(r)), 'seed': r['seed']} for r in rr]
            profiles[profile]={'calibrated':averaged([stats(c) for c in rc]),'raw':averaged([stats(c) for c in raw]),'support_per_seed':np.sum(rc[0],axis=1).tolist(), 'eligible_negative_statistics_by_seed': candidate_stats}
        results[arm]=dict(parameters=rr[0]['parameters'],width=rr[0]['width'],
                          aggregate=averaged([stats(r['aggregate_confusion']) for r in rr]),
                          raw=averaged([stats(r['aggregate_raw_confusion']) for r in rr]),
                          macro_f1_by_seed=[stats(r['aggregate_confusion'])['macro_f1'] for r in rr],
                          latency=averaged([r['latency'] for r in rr]),
                          train_seconds_mean=float(np.mean([r['train_seconds'] for r in rr])),
                          unsupported_raw_links_per_seed=float(np.mean([sum(p['unsupported_raw_links'] for k,p in r['profiles'].items() if '/shift' in k) for r in rr])),
                          profiles=profiles)
        if arm in ('A','E'):
            aux={}
            for name in (('file','network','evidence') if arm=='E' else ('file','network')):
                rates=[]
                for r in rr:
                    cp=[p['aux_evidence'] if name=='evidence' else p['aux_domains'][name] for k,p in r['profiles'].items() if '/shift' in k]
                    tp=sum(p['tp'] for p in cp);fp=sum(p['fp'] for p in cp);fn=sum(p['fn'] for p in cp)
                    rates.append({'precision':ratio(tp,tp+fp),'recall':ratio(tp,tp+fn),'f1':ratio(2*tp,2*tp+fp+fn)})
                aux[name]=averaged(rates)
            results[arm]['auxiliary']=aux
            # Slices test available-domain preservation with the opposite
            # source entirely absent; the primary label is always uncertain.
            for missing,name in [('missing_file','network'),('missing_network','file')]:
                rates=[]
                for r in rr:
                    cp=[p['aux_domains'][name] for k,p in r['profiles'].items() if k.startswith(missing+'/shift')]
                    tp=sum(p['tp'] for p in cp);fp=sum(p['fp'] for p in cp);fn=sum(p['fn'] for p in cp)
                    rates.append({'precision':ratio(tp,tp+fp),'recall':ratio(tp,tp+fn),'f1':ratio(2*tp,2*tp+fp+fn)})
                profiles[missing]['available_domain']=averaged(rates)
    eligible=[a for a in ARMS if results[a]['aggregate']['false_link_rate']<=.05]
    fixed=[a for a in eligible if not a.endswith('_match')]
    best=max(fixed,key=lambda a:results[a]['aggregate']['macro_f1']) if fixed else None
    best_all=max(eligible,key=lambda a:results[a]['aggregate']['macro_f1']) if eligible else None
    compare={}
    if best:
        for a in ARMS:
            diffs=np.array(results[best]['macro_f1_by_seed'])-np.array(results[a]['macro_f1_by_seed'])
            compare[a]={'mean_delta':float(diffs.mean()),'min_delta':float(diffs.min()),'max_delta':float(diffs.max()),'wins':int((diffs>1e-9).sum()),'ties':int((abs(diffs)<=1e-9).sum())}
    summary={'fixed_width_winner':best,'all_arms_winner':best_all,'arms':results,'paired_fixed_winner_vs':compare,'classes':list(s.CLASSES),'profiles':list(s.PROFILES),
             'notes':'Synthetic research ranking. Per-profile eligible-negative counts and intervals are reported by seed because fitted models share test cohorts. Deployment qualification requires independent native evidence and an approved operating threshold.'}
    args.output.parent.mkdir(parents=True,exist_ok=True)
    args.output.write_text(json.dumps(summary,indent=2,allow_nan=False)+'\n')
    print('| Arm | Macro F1 | Linked recall | False links | Uncertain recall | Parameters | p95 CPU ms |')
    print('|---|---:|---:|---:|---:|---:|---:|')
    for a,r in results.items():
        d=r['aggregate']
        f=lambda key:f"{100*d[key]:.2f}%"
        print('|',a,'|',f('macro_f1'),'|',f('linked_recall'),'|',f('false_link_rate'),'|',f('uncertain_recall'),'|',r['parameters'],'|',f"{r['latency']['p95_ms']:.3f}",'|')
    print('SUMMARY '+json.dumps(summary,separators=(',',':'),allow_nan=False),flush=True)
if __name__=='__main__':
    main()
