"""Authored synthetic shift workload for development, with fixed preferred/check labels.

No labels enter observations; each case uses only synthetic local histories.
This is a challenge, not real-device or native deployment evidence.
"""
import hashlib
import random
from scenarios import record
from holdout_v2 import STRATA

SEED = 701933
CONTRACT = "singleton"

def panel(seed=SEED):
    return [case(group, i, seed) for group in (*STRATA, CONTRACT)
            for i in range(128 if group == CONTRACT else 256)]

def case(group, index, seed):
    rng = random.Random(f"shift/{seed}/{group}/{index}")
    now = 1_930_000_000_000 + rng.randrange(2_000_000)
    variant = index % 4
    same = f"cohort-{index}-relay.invalid"
    addr = f"2001:db8:77::{index+1:x}"
    digest = hashlib.sha256(same.encode()).hexdigest()
    rows = []
    def add(age, kind, subject, **fields):
        rows.append(record(kind, subject, now-age, **fields))
    def request(age, host=same, job="schedule-runner"):
        add(age, "request", "fetcher", host=host, job_id=job, app="Synthetic")
    def interface(age, name, rate):
        duration=rng.choice((2_000,7_000,12_000))
        add(age,"interface",name,duration_ms=duration,sent=int(rate*duration/1000),
            received=rng.randrange(50,18000))
    # More mixed background, with identifiers independently scoped away from
    # the labelled focus and no deliberately conflicting evidence.
    for q in range(rng.randint(6,21)):
        age=rng.randint(1_000,3_590_000)
        if q%4==0:
            add(age,"file",f"batch-{q}.dat",sha256="d"*64)
        elif q%4==1:
            add(age,"socket",f"[2001:db8:66::{q+1:x}]:80",ip=f"2001:db8:66::{q+1:x}",app="Background")
        elif q%4==2:
            request(age,f"task-{q}.invalid","unrelated-task")
        else:
            interface(age,"unrelated-nic",rng.randrange(100,18000))
    desired=("wait",)
    if group in ("rapid_requests","competing_hosts","simultaneous_cues"):
        retry=group!="competing_hosts" and variant!=3
        link=group!="rapid_requests" and variant!=3
        if link:
            add(rng.choice((180,3_500,13_000,34_000,97000,575_000)),"file",
                f"manifest-{index}.data",host=same,sha256=digest)
        for j in range(rng.randint(2,11)):
            age=(j+1)*rng.choice((320,2700,5100,8_700))
            request(age, same if retry and j%2==0 else f"competitor-{j}.invalid")
        request(0)
        desired=("link_host","review_job") if link and retry else ("link_host",) if link else ("review_job",) if retry else ("destination",)
    elif group=="retention_chronology":
        age=(599_500,600_500,-200,25_000)[variant]
        add(age,"file","retired-index",host=same,sha256=digest)
        for j in range(rng.choice((12,21,29,36))):
            request(rng.randint(1500,48_000), f"r-{j}.invalid")
        request(0)
        desired=("link_host",) if 0<=age<=600_000 else ("destination",)
    elif group=="file_history":
        add(rng.randint(150,590_000),"file","sample" if variant==1 else "prior-copy",
            sha256=digest if variant==0 else "1"*64)
        add(0,"file","sample",sha256=digest)
        desired=("file_history",) if variant<=1 else ("wait",)
    elif group=="interface_baseline":
        rate=rng.randrange(1_000,480_000)
        for j in range(rng.randint(3,12),0,-1):
            interface(j*6500,"tun3" if variant==2 else "en2",rate*rng.uniform(.91,1.09))
        if variant==3:
            add(1300,"gap","en2")
        interface(0,"en2",rate*(rng.uniform(.98,1.02) if variant==1 else rng.uniform(11,33)))
        desired=("baseline",) if variant==0 else ("wait",)
    elif group=="socket_continuity":
        for j in range(1,rng.randint(2,8)):
            add(j*34000,"socket",f"[{addr}]:8443",ip=addr,app="Index")
        ip=f"2001:db8:78::{index+1:x}" if variant==1 else addr
        add(0,"socket",f"[{ip}]:8443",ip=ip,app="Export" if variant==0 else "Index")
        desired=(("applications",),("destination",),("wait",),("wait",))[variant]
    elif group=="wait_incomplete":
        add(rng.randint(1000,6500),"gap","en2")
        interface(0,"en2",rng.randrange(100_000,4_000_000))
    elif group==CONTRACT:
        add(0,("gap","removed","lookup","file")[variant],"missing")
    else:
        raise ValueError(group)
    focus=rows.pop()
    # Arrival ordering rather than event-time ordering, including some future
    # timestamps that must not be used by a past-only policy.
    rows.sort(key=lambda e:e["at_ms"])
    rows.append(focus)
    for i,e in enumerate(rows,1):
        e["id"]=i
    return {"observations":rows,"group":group,"desired":desired}
