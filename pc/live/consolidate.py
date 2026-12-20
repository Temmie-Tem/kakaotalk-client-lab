"""Read-only cross-check of this study. Writes derived tables only in the private review directory."""
from pathlib import Path
from collections import Counter
from datetime import datetime
from hashlib import sha256
from zoneinfo import ZoneInfo
import csv, json, os, sys

os.umask(0o077)
repo=Path(__file__).resolve().parents[2]
run=repo/'pc/runtime/20261219-025326'
pcap=run/'pcap/20261219-030617'
prof=run/'performance/20261219-032250'
out=run/'review'
out.mkdir(exist_ok=True,mode=0o700)
def js(p):return json.loads(p.read_text())
def dump(name,data): (out/name).write_text(json.dumps(data,ensure_ascii=False,indent=2)+'\n')
def table(name,data):
    with (out/name).open('w',newline='') as f:
        w=csv.DictWriter(f,fieldnames=data[0])
        w.writeheader()
        w.writerows(data)

def verify():
    checks={}
    for file,base in [(repo/'evidence/SHA256SUMS',repo),(repo/'pc/evidence/SHA256SUMS',repo/'pc'),
                      (repo/'pc/evidence/sha256.txt',repo/'pc')]+[(p/'SHA256SUMS',p) for p in
                          (run/'separated',pcap,pcap/'analysis',prof)]:
        for line in file.read_text().splitlines():
            key,name=line.split(None,1)
            p=base/name
            with p.open('rb') as f:
                h=sha256()
                for block in iter(lambda:f.read(1048576),b''):h.update(block)
            assert h.hexdigest()==key, p
            checks[str(p.relative_to(repo))]=key
    return checks
checks=verify()
def readrows(p):
    with p.open() as f:
        for line in f:
            if line.endswith('\n'):yield json.loads(line)
record=list(readrows(run/'metrics.jsonl'))
origin=next(x for x in record if x['event']=='before_launch')
end=next((x for x in record if x['event']=='measurement_stopped'),None)
if end is None:
    assert '--preview' in sys.argv,'Wait for a completed run or use --preview for 40 min.'
def rel(x):return round(x['t']-origin['t'],4)
limit=rel(end) if end else 2400
samples=[x for x in record if x['event']=='sample' and rel(x)<=limit]
assert rel(samples[-1])>limit-1
assert all(x['t']<y['t'] for x,y in zip(samples,samples[1:]))
def bounds(t):return next(x for x in reversed(samples) if rel(x)<=t) if t else origin
def net(a,b):return {k:b['net'][k]-a['net'][k] for k in ('tx','rx','tx_pkts','rx_pkts')}
procs=[(rel(s),next(iter(s['processes'].values()))) for s in samples if s.get('processes')]
files=[(rel(s),s['files']) for s in samples if 'files' in s]
def at(lst,t):return next(v for ts,v in reversed(lst) if ts<=t)
def cpu(a,b):
    window=[(t,p['cpu_ticks']) for t,p in procs if a<t<=b]
    return round(100*(window[-1][1]-window[0][1])/((window[-1][0]-window[0][0])*origin['hz']),2)
def wal(a,b):
    c=Counter()
    for t,s in files:
        if a<t<=b:
            for change in s['changes']:
                if change['file'].endswith('-wal'):c[change['file']]+=change['delta']
    return c
def trial(source,direction,mark):
    t=rel(mark)
    a=t-8;b=t+2
    w=wal(a,b)
    metrics=net(bounds(a),bounds(b))
    assert sum(a<rel(x)<=b for x in samples)==40
    assert sum(w.values())==at(files,b)['db_bytes']-at(files,a)['db_bytes']
    return dict(source=source,direction=direction,marker=mark['marker'],
                time_kst=(datetime.fromtimestamp(mark['t']+offset, kst)).strftime('%H:%M:%S.%f')[:12],
                elapsed_s=t,**metrics,wal_002=w['db002-wal'],wal_019=w['db019-wal'],wal_029=w['db029-wal'],
                wal_other=sum(v for k,v in w.items() if k not in ('db002-wal','db019-wal','db029-wal')),
                wal_total=sum(w.values()),rss_mib=round(at(procs,b)['VmRSS']/1024,2))
marks=list(readrows(run/'markers.jsonl'))
kst=ZoneInfo('Asia/Seoul')
start=datetime.fromisoformat(js(run/'time_alignment.json')['estimated_local_start']).replace(tzinfo=kst)
offset=start.timestamp()-origin['t']
windows=js(pcap/'comparison.json')['windows']
perf=js(prof/'correlation.json')
trials=[]
for m in js(run/'separated/trials.json'):
    if not m['label'].startswith('PC_'): continue
    mark=next(x for x in marks if x['t']==m['t'])
    row=trial('separated','TX' if 'send' in m['label'] else 'RX',mark)
    saved=js(run/'separated'/(m['label']+'.json'))
    assert row['wal_total']==saved['wal_total'] and all(row[k]==saved['net'][k] for k in ('tx','rx','tx_pkts','rx_pkts'))
    trials.append(row)
for w in windows:
    mark=next(x for x in marks if abs(x['t']+offset-datetime.fromisoformat(w['marked_at']+'+09:00').timestamp())<0.002)
    row=trial('pcap','TX' if w['confirmed_direction']=='PC_to_B' else 'RX',mark)
    assert w['match'] and row['wal_total']==w['wal_total'] and all(row[k]==w['interface'][k] for k in w['interface'])
    trials.append(row)
for m in perf['marks']:
    row=trial('perf','TX' if m['marker']=='sent' else 'RX',m)
    saved=next(x for x in perf['windows'] if x['label']==m['marker'])
    assert all(row[k]==saved['metrics']['net'][k] for k in ('tx','rx','tx_pkts','rx_pkts'))
    assert row['wal_total']==sum(js(prof/'breakdown.json')['wal_bytes_by_window'][m['marker']].values())
    trials.append(row)
assert Counter(r['direction'] for r in trials)=={'TX':4,'RX':4}
assert all(y['elapsed_s']-x['elapsed_s']>10 for x,y in zip(trials,trials[1:]))
table('trials.csv',trials)
series=[]
bins=list(range(10,int(limit)+1,10))
if bins[-1]<limit:bins.append(limit)
for a,t in zip([0]+bins,bins):
    p=at(procs,t)
    f=at(files,t)
    series.append(dict(end_s=t,rss_mib=round(p['VmRSS']/1024,2),cpu_pct=cpu(a,t),threads=p['Threads'],
                       db_files=f['db_files'],db_bytes=f['db_bytes'],**net(bounds(a),bounds(t))))
table('series.csv',series)
spans=[]
for a,b in [(15,65),(151.3,172),(390,400),(960,1680),(2040,2340),(0,limit)]:
    peak=max(p['VmRSS'] for t,p in procs if a<t<=b)
    spans.append(dict(start=a,end=b,cpu=cpu(a,b),peak_rss_mib=round(peak/1024,2),
                      end_rss_mib=round(at(procs,b)['VmRSS']/1024,2),**net(bounds(a),bounds(b))))
assert all(sum(x[k] for x in series)==spans[-1][k] for k in ('tx','rx','tx_pkts','rx_pkts'))
conditions=[(round(t,3),x['delta']) for t,f in files for x in f['changes'] if x['file']=='db029-wal']
summary=dict(run=run.name,source_sha256_entries=len(checks),limit_s=limit,observed_s=rel(samples[-1]),
             samples=len(samples),files=len(files),process_samples=len(procs),stop=rel(end) if end else None,
             unavailable=sum(x['event']=='unavailable' and rel(x)<=limit for x in record),spans=spans,
             db029_all_changes=conditions,final=series[-1])
if end:
    for file in ['metrics.jsonl','markers.jsonl']:
        checks[str((run/file).relative_to(repo))]=sha256((run/file).read_bytes()).hexdigest()
dump('checked.json',checks)
dump('summary.json',summary)
print(summary)
