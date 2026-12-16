"""Validate a reviewed evidence ledger. This cannot authenticate the evidence."""
import json, re, sys
from pathlib import Path
from hashlib import sha256

EXPECTED = '94ed56e023636f1240dd44cffc6a3e6b3c2a8081e932869e6007498bbc0ca750'
def require(condition,message):
    if not condition:
        raise ValueError(message)
def unique(items):
    result={}
    for key,value in items:
        require(key not in result,'Duplicate key '+key)
        result[key]=value
    return result
def read(path):
    return json.loads(path.read_text(encoding='utf-8'),object_pairs_hook=unique)
def filled(value):
    return isinstance(value,str) and value.strip().lower() not in ('','unknown','none','tbd','n/a','pending')
def assess(d):
    path=Path(__file__).with_name('gates.json')
    require(sha256(path.read_bytes()).hexdigest()==EXPECTED,'Gate list changed. Restore original gates.json.')
    g=read(path)
    require(set(d)=={'revision','blockers','checks'},'Expected revision, blockers, checks')
    rev=d['revision']
    require(rev=='' or re.fullmatch('[0-9a-f]{40}',rev),'Use full lowercase Git SHA')
    blocking=d['blockers']
    require(blocking is None or (isinstance(blocking,list) and all(filled(x) for x in blocking)),'Invalid blockers')
    rows=d['checks']
    require(set(rows)=={k for c in g.values() for k in c['checks']},'Missing or extra check IDs')
    scores=[]
    ready=bool(rev) and blocking==[]
    print('Revision',rev or 'unassigned','| Blockers',blocking if blocking is not None else 'untriaged')
    for key,c in g.items():
        score=0
        missing=[]
        for code,gate in c['checks'].items():
            r=rows[code]
            require(set(r)=={'status','revision','reviewer','evidence','actual'} and all(isinstance(v,str) for v in r.values()),code+' invalid fields')
            require(r['status'] in ('unknown','blocked','fail','pass'),code+' invalid status')
            if r['status']=='pass':
                require(rev and r['revision']==rev and all(filled(r[k]) for k in ['reviewer','actual','evidence']),code+' incomplete or stale pass')
                score+=gate['points']
            elif gate['required']:
                missing.append(code)
        if all(rows[code]['status']=='unknown' for code in c['checks']):
            print(f"{key:4} unassessed  {c['name']}")
            ready=False
            continue
        scores.append(score)
        passed=score>85 and not missing
        ready=ready and passed
        print(f"{key:4} {score:3}/100  {c['name']}  ", 'PASS' if passed else 'Outstanding '+', '.join(missing))
    print('Minimum recorded points',min(scores) if len(scores)==len(g) else 'unassessed','|', 'CRITERIA RECORDED' if ready else 'INCOMPLETE')
    return 0 if ready else 1

if __name__=='__main__':
    try:
        require(len(sys.argv)==2,'Usage: python3 readiness.py ledger.json')
        sys.exit(assess(read(Path(sys.argv[1]))))
    except (ValueError,OSError,TypeError,KeyError,AttributeError) as exc:
        print('Invalid ledger:',exc,file=sys.stderr)
        sys.exit(2)
