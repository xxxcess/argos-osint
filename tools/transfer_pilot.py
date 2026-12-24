"""Isolated CI probe. Generate examples in a disposable checkout."""
from pathlib import Path
import subprocess
import json

def run(package, source):
    folder = Path("crates", package, "examples")
    folder.mkdir(exist_ok=True)
    (folder / "transfer_probe.rs").write_text(source)
    return json.loads(subprocess.check_output([
        "cargo", "run", "--locked", "-q", "-p", package, "--example", "transfer_probe"
    ]))

classic = run("fleetworks-bbk-engine", r"""
use fleetworks_bbk_engine::{Actor,GameState,planner,perspective};
use fleetworks_bbk_contracts::{Ruleset,RosterEntry,UnitKind::*,DecisionSource,Command};
fn main(){
    let rules=Ruleset::for_version(4).unwrap();
    let mut games=vec![];
    for seed in 0..48 {
        let mut kinds=[Knight,Banner,Bomber];
        kinds.rotate_left(seed%3);
        if seed%2==1 { kinds.swap(0,1); }
        let a=kinds.map(|k|RosterEntry::new(k,false));
        let mut b=a.clone();
        b.rotate_left((seed/6)%3);
        let (initial,_)=GameState::new(rules,&a,&b,seed as u64);
        assert!(initial.is_classic());
        let mut s=initial.clone();
        let mut tape=vec![];
        for turn in 0..16 {
            let Some(u)=s.active() else { break };
            let belief=perspective::belief_state(&s,u.team);
            let plans=planner::shortlist(&belief,rules);
            if plans.is_empty(){break}
            let plan=&plans[(seed*7+turn*3)%plans.len().min(4)];
            let id=u.id.clone();
            for cmd in plan.commands.iter().chain(std::iter::once(&Command::EndTurn)){
                let actor=Actor{unit:&id,expected_revision:s.revision,controller_epoch:s.controller_epoch,source:DecisionSource::Manual};
                let step=s.apply(rules,&actor,cmd).unwrap();
                s=step.state;
                tape.push((id.clone(),cmd.clone(),s.canonical_hash()));
                if step.closed.is_some() || s.active_unit.as_ref()!=Some(&id){break}
            }
        }
        let mut replay=initial;
        let mut frames=vec![];
        let mut frame=vec![];
        for (id,cmd,hash) in tape{
            let actor=Actor{unit:&id,expected_revision:replay.revision,controller_epoch:replay.controller_epoch,source:DecisionSource::Manual};
            let step=replay.apply(rules,&actor,&cmd).unwrap();
            replay=step.state;
            assert_eq!(replay.canonical_hash(),hash);
            let c=replay.unit(&id).unwrap().cell;
            frame.push((c.x,c.y));
            if step.closed.is_some(){frames.push(std::mem::take(&mut frame));}
        }
        if frames.len()>=12 {games.push(frames);}
    }
    println!("{}",serde_json::to_string(&games).unwrap());
}
""")
print("hash verified Classic traces",len(classic),flush=True)
assert len(classic)>=12
bank = run("fleetworks-vigil-runtime", r"""
use fleetworks_vigil_runtime::watch::{Sampler,net};
#[tokio::main]
async fn main(){
    let events=net::ToolEvents::default();
    let mut bank=vec![];
    for k in 0..8 {
        for n in 1..=10 {
            let dir=tempfile::tempdir().unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir.path(),std::fs::Permissions::from_mode(0o700)).unwrap();
            let mut sampler=Sampler::scoped(&events,"pilot",true,true);
            sampler.sample(dir.path());
            let host=format!("s{k}.invalid");
            let url=url::Url::parse(&format!("https://{host}/")).unwrap();
            events.scope("pilot","probe",async {
                for j in 0..n {
                    let path=dir.path().join(format!("s{k}-{j}.txt"));
                    std::fs::write(&path,b"pilot").unwrap();
                    std::fs::set_permissions(&path,std::fs::Permissions::from_mode(0o600)).unwrap();
                    net::attempt("probe",&url);
                }
            }).await;
            let mut files=vec![];
            let mut requests=vec![];
            for _ in 0..12 {
                for obs in sampler.sample(dir.path()){
                    if obs.sha256.is_some(){files.push(obs.subject);}
                    if obs.job_id.as_deref()==Some("probe") {requests.push(obs.host.unwrap());}
                }
                if files.len()==n && requests.len()==n {break}
            }
            assert_eq!(files.len(),n);
            assert_eq!(requests.len(),n);
            bank.push((files,requests));
        }
    }
    println!("{}",serde_json::to_string(&bank).unwrap());
}
""")

import numpy as np
from sklearn.ensemble import ExtraTreesClassifier
from sklearn.metrics import average_precision_score,roc_curve,f1_score

def feature(rows):
    # 12 frames by 8 locations. Keep only activity counts.
    x=np.array([np.bincount(r,minlength=8) for r in rows])
    b=x[:8].mean(0)
    d=x[8:]-b
    return np.r_[x.flatten(),x.sum(1),np.abs(d).sum(1),x[8:,b==0].sum(1),
                 x[:8].std(0).sum(),(b>0).sum()]

def sample(mode,seed,n):
    rng=np.random.default_rng(seed)
    X,Y=[],[]
    for i in range(n):
        target=mode in ('file','network')
        y=rng.choice(3,p=[.8,.1,.1] if target else [ .5,.25,.25])
        home=rng.integers(8)
        rate=rng.integers(1,6 if mode=='Kingdoms' or target else 4)
        start=rng.integers(8,12) if target else 8
        game=classic[rng.integers(len(classic))]
        offset=rng.integers(len(game)-11)
        rows=[]
        for t in range(12):
            count=max(1,rate+rng.integers(-1,2))
            loc=(home+int(rng.random()<.2))%8
            if mode=='Classic':
                row=[(x//3+2*(z//3))%8 for x,z in game[offset+t]]
                count=len(row)
            if target and rng.random()<(.09 if mode=='file' else .17):
                count+=2
                loc=(home+2)%8 if mode=='file' else home
            if t>=start:
                change=t-7 if mode=='Infiltration' else (rng.integers(2,5) if target else 4)
                if y==1: count+=change
                if y==2 and (mode!='Infiltration' or rng.random()<change/4):
                    loc=(home+4)%8
                    if mode=='Classic': loc=(rows[0][0]+4)%8
                elif mode=='Classic': loc=row[-1]
            if mode=='Classic':
                row=([loc]*count if y==2 and t>=start else row+[row[-1]]*(count-len(row)))
            elif target:
                obs=bank[10*loc+min(count,10)-1][int(mode=='network')]
                row=[int(v.split('/')[-1][1]) for v in obs]
            else:
                row=[loc]*count
            rows.append(row)
        X.append(feature(rows))
        Y.append(y)
    return np.array(X),np.array(Y)

for seed in range(5):
    targets={d:sample(d,100+seed+50*(d=='network'),500) for d in ('file','network')}
    for mode in ['Classic','Kingdoms','Infiltration','Generic']:
        x,y=sample(mode,seed,600)
        for view,sl in [('heatmap',slice(0,96)),('history',slice(96,None))]:
            model=ExtraTreesClassifier(n_estimators=64,min_samples_leaf=4,random_state=seed).fit(x[:,sl],y)
            for domain in ['file','network']:
                a,b=targets[domain]
                a=a[:,sl]
                p=1-model.predict_proba(a)[:,0]
                fp,tp,_=roc_curve(b>0,p)
                print('RESULT',view,seed,mode,domain,average_precision_score(b>0,p),tp[fp<=.05].max(),f1_score(b,model.predict(a),labels=[1,2],average='macro'),flush=True)
