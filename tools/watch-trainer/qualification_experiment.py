"""Matched open-simulation Vigil challenger gate experiment, no native/release qualification.

Reproduce all 15 predeclared fits. Frozen legacy and stress panels are public
regressions, not a sealed holdout. Fresh same-mechanism and authored-shift seeds
are separate from calibration. This command never writes deployed weights.
"""
import argparse
import hashlib
import json
import multiprocessing as mp
import os
from pathlib import Path
for variable in ("OPENBLAS_NUM_THREADS", "OMP_NUM_THREADS", "MKL_NUM_THREADS"):
    os.environ[variable] = "1"
import numpy as np
from challenge import (SEED, CONTRACT, STRATA, case, score, training_split, calibrate_cost_sensitive)
from development import EPOCHS, crossed, inputs
from network import fit, forward, probabilities
from scenarios import ACTIONS, eligible, encode
from train import WAIT, build, metrics, predict, serialized

CAL_SEED=20261218
FRESH_TEST_SEED=20261219
AUTHORED_CAL_SEED=701935
AUTHORED_FRESH_SEED=701937
SEEDS=tuple(range(913577, 913592))
DATA=None
from qualification_gate import calibrate_gate, predict_gate, non_wait_scores
from qualification_shift import panel as authored_shift_panel

def challenge(seed,rows=None):
    if rows is None:
        rows=[case(group,i,seed=seed) for group in (*STRATA,CONTRACT)
              for i in range(256 if group==CONTRACT else 400)]
    return rows, inputs(rows,np.stack([encode(u['observations']) for u in rows]),'bounded_summary'),np.array([eligible(u['observations'][-1]) for u in rows]),np.array([ACTIONS.index(u['desired'][0]) for u in rows])

def groups(rows):
    return np.array([r['observations'][-1]['kind'] for r in rows])
def accepted(rows):
    return np.array([[a in r["desired"] for a in ACTIONS] for r in rows])

def make_data():
    x, m, y = training_split('train', 'bounded_summary')
    base, cm, cy, calrows, _ = build('calibration', None)
    cx, crossed_cal, _ = crossed(calrows, base, cm, SEED)
    lcal = np.eye(len(ACTIONS), dtype=bool)[cy]
    calibration = [
        ('legacy_crossed', crossed_cal, inputs(crossed_cal, cx, 'bounded_summary'), cm, lcal),
        ('legacy_uncrossed', calrows, inputs(calrows, base, 'bounded_summary'), cm, lcal),
    ]
    for name, seed, rows in (
        ('stress_1', CAL_SEED, None),
        ('stress_2', 20261216, None),
        ('authored', None, authored_shift_panel(AUTHORED_CAL_SEED)),
    ):
        rows, feats, mask, _ = challenge(seed, rows)
        calibration.append((name, rows, feats, mask, accepted(rows)))
    testbase, tm, ty, trows, _ = build('holdout', None)
    tests = [
        ('legacy', trows, inputs(trows, testbase, 'bounded_summary'), tm, ty),
    ]
    for name, seed, rows in (
        ('stress', SEED, None),
        ('fresh', FRESH_TEST_SEED, None),
        ('authored', None, authored_shift_panel()),
        ('authored_fresh', None, authored_shift_panel(AUTHORED_FRESH_SEED)),
        ('new_stress', 20261221, None),
        ('new_authored', None, authored_shift_panel(701939)),
    ):
        rows, feats, mask, truth = challenge(seed, rows)
        tests.append((name, rows, feats, mask, truth))
    return (x,m,y,cy,calibration,tests)


def gate_masks(mask):
    return np.column_stack((np.ones(len(mask),dtype=bool), mask.sum(axis=1)>1))


def one(seed):
    x,m,y,cy,calibration,tests = DATA
    fit_args = dict(epochs=EPOCHS, pooling='attn_count', weight_decay=1e-3,
                    cosine_lr=True, label_smoothing=.01, max_grad_norm=5.)
    w = fit(x,m,y,seed,**fit_args)
    g = fit(x,gate_masks(m),(y!=WAIT).astype(int),seed,**fit_args)
    def arms(feats, mask):
        rank_logits=forward(feats,w,'attn_count')[0]
        rank_score=non_wait_scores(rank_logits,mask)[0]
        binary_score=probabilities(forward(feats,g,'attn_count')[0],gate_masks(mask))[:,1]
        return rank_logits, dict(rank_gate=rank_score, binary_gate=binary_score,
                                 consensus_gate=(rank_score+binary_score)/2)
    panels=[]
    for name, rows, feats, mask, truth in calibration:
        rank_logits, gates=arms(feats,mask)
        panels.append((rank_logits,mask,truth,groups(rows),gates))
    cutoff=calibrate_cost_sensitive(panels[0][0],panels[0][1],cy)
    receipts={name:calibrate_gate([(*p[:4],p[4][name]) for p in panels])
              for name in ('rank_gate','binary_gate','consensus_gate')}
    # Selection is predeclared and only sees calibration, never the open tests.
    selected=min(receipts, key=lambda n: (receipts[n]['normalized_violation'],
                   receipts[n]['max_normalized_rate'], receipts[n]['mean_error'],
                   ('rank_gate','binary_gate','consensus_gate').index(n)))
    results={name:{} for name in ('old','rank_gate','binary_gate','consensus_gate')}
    for testname, rows, feats, mask, truth in tests:
        logits,gates=arms(feats,mask)
        for name in results:
            if name == 'old':
                pred=predict(logits,mask,cutoff)
            else:
                pred=predict_gate(logits,mask,groups(rows),receipts[name]['thresholds'],
                                  gate_scores=gates[name])
            if testname=='legacy':
                ins=mask.sum(axis=1)>1
                result=metrics(pred[ins],mask[ins],truth[ins])
                result.update(wait=int(np.sum(truth[ins]==WAIT)),non_wait=int(np.sum(truth[ins]!=WAIT)),
                              contract=int(np.sum(~ins)),contract_ok=int(np.sum(pred[~ins]==WAIT)))
            else:
                result=score(rows,[ACTIONS[i] for i in pred])
            results[name][testname]=result
    results['selected']=results[selected]
    passes=all(panel_pass(n,v) for n,v in results['selected'].items())
    return dict(seed=seed,selected_gate=selected,calibration=receipts,cutoff=cutoff,arms=results,
                qualified=receipts[selected]['feasible'] and passes)

def panel_pass(name, result):
    if name == 'legacy':
        r = result
        return (r['ineligible'] == 0 and r['contract_ok'] == r['contract'] and
                r['missed_actions'] * 100 < 5*r['non_wait'] and
                r['unnecessary_actions'] * 100 < 2*r['wait'])
    r = result['counts']
    return (result['unsupported'] == 0 and r.get('contract_ok',0) == r['contract'] and
            r.get('missed',0)*100 < 5*r['non_wait'] and
            r.get('unnecessary',0)*100 < 2*r['wait'])


def digest(rows):
    return hashlib.sha256(''.join(serialized(row) for row in rows).encode()).hexdigest()


if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--out', type=Path, required=True)
    parser.add_argument('--workers', type=int, default=4, choices=(1,2,3,4))
    args=parser.parse_args()
    if args.out.exists():
        raise ValueError('output exists')
    DATA=make_data()
    with mp.get_context('fork').Pool(args.workers) as p:
        results=[]
        for a in p.imap_unordered(one,SEEDS):
            results.append(a)
            print(json.dumps(dict(seed=a['seed'], qualified=a['qualified'],
                                  screens={n:panel_pass(n,v) for n,v in a['arms']['selected'].items()})),
                  flush=True)
    results.sort(key=lambda a:a['seed'])
    report=dict(schema='vigil-open-gate-development-v1',native_qualified=False,
                release_qualified=False, fit_seeds=SEEDS, qualified_seeds=[v['seed'] for v in results if v['qualified']],
                all_qualified=all(v['qualified'] for v in results), fit=dict(epochs=EPOCHS,
                         pooling='attn_count', weight_decay=1e-3, cosine_lr=True, label_smoothing=.01,max_grad_norm=5.,
                         two_fits_per_seed=True, rank_checkpoint_shared=True, extra_binary_gate_fit=True),
                calibration={name:digest(rows) for name,rows,*_ in DATA[4]},
                evaluation={name:digest(rows) for name,rows,*_ in DATA[5]},seed_runs=results)
    with args.out.open('x') as fp:
        json.dump(report,fp,indent=2,allow_nan=False)
        fp.write('\n')
