"""Summarize performance noise and preserve anonymous, relative thread ranks."""
from perf_window import *
from phase import base,samples

d=latest()
assert d.name=='20261219-032250'
data=json.loads((d/'correlation.json').read_text())
status=json.loads((d/'summary.json').read_text())
assert status['record_exit']==status['decoder_exit']==0
counts=Counter()
cpu=Counter()
draw=Counter()
gpu=Counter()
socket=Counter()
stacks=Counter()
windows=data['windows']
def events():
    for w in windows:
        a,b=w['start'],w['end']
        result=Counter()
        for s in samples:
            if a<s['t']<=b:
                for row in s.get('files',{}).get('changes',[]):
                    if row['file'].endswith('-wal'):result[row['file']]+=row['delta']
        yield w['label'],dict(result)
for t,i,e,stack in read(d/'samples.jsonl'):
    counts[e]+=1
    counts['multi']+=int(len(stack)>1)
    counts['unresolved']+=int('?' in stack)
    counts['app']+=int('KakaoTalkUI' in stack)
    if e=='cpu':
        cpu[i]+=1
        if any(classify(s)=='display' for s in stack):draw[i]+=1
        if 'dxgi.dll' in stack:gpu[i]+=1
    k=transport_kind(stack)
    if k:
        socket[k]+=1
        stacks[(k,' ← '.join(stack[:11]))]+=1
assert counts['cpu']==status['counts']['cpu'] and counts['switch']==status['counts']['switch']
assert counts['multi']==status['counts']['multiframe']
report=dict(counts=counts,top_cpu_threads=[dict(rank=rank+1,cpu_samples=n,share_pct=round(100*n/counts['cpu'],2),
        display_samples=draw[i],dxgi_samples=gpu[i]) for rank,(i,n) in enumerate(cpu.most_common(8))],
        socket_contexts=socket,socket_stacks=[dict(context=k,leaf_first=stack,samples=n) for (k,stack),n in stacks.most_common()],
        wal_bytes_by_window=dict(events()),dxgi_cpu=sum(gpu.values()),display_cpu=sum(draw.values()))
(d/'breakdown.json').write_text(json.dumps(report,indent=2,ensure_ascii=False))
for k,v in report.items():
    if k!='socket_stacks':print(k,v)
