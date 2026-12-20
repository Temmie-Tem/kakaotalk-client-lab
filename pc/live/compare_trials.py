"""Compare a specific run using a separate annotation layer, preserving the original button labels."""
import json, os, hashlib
from phase import folder, rows, samples, time_s, phase, records
from collections import Counter
os.umask(0o077)
assert folder.name=='20261219-025326'
dst=folder/'separated'
metadata=json.loads((dst/'annotations.json').read_text())
marks=list(rows(folder/'markers.jsonl'))
selected=[r for r in marks if r['marker']=='received' and r['t']>=9723]
for i,s in enumerate(selected[:2]):
    metadata.append({'t':s['t'],'label':f'PC_receive_{i+1}','basis':'received marker following explicit B to PC cue'})
assert all(x['t'] in {y['t'] for y in marks} for x in metadata)
for trial in metadata:
    if trial['label'].startswith('exclude'):continue
    t=time_s(trial)
    if t+4>time_s(samples[-1]):continue
    summary=phase(t-8,t+2)
    summary['window_s']=[-8,2]
    summary.pop('details',None)
    counts=Counter()
    for d in samples:
        if t-8<time_s(d)<=t+2:
            for c in d.get('files',{}).get('changes',[]):
                if c['file'].endswith('-wal'):counts[c['file']]+=c['delta']
    summary['wal_growth']=dict(counts)
    summary['wal_total']=sum(counts.values())
    summary['label']=trial['label']
    summary['marker']=trial['t']
    summary['elapsed_marker']=t
    print(trial['label'],t,summary['net'],counts,summary['wal_total'],summary['samples'])
    (dst/(trial['label']+'.json')).write_text(json.dumps(summary,indent=2))
if len(selected)>=2 and time_s(samples[-1])>time_s(selected[1])+10:
    end=selected[1]['t']+10
    for name in ('markers','metrics'):
        f=name+'.jsonl'
        with (dst/f).open('wb') as out, (folder/f).open('rb') as inp:
            for l in inp:
                if l.endswith(b'\n') and 9580<=json.loads(l)['t']<=end: out.write(l)
    (dst/'trials.json').write_text(json.dumps(metadata,indent=2))
    (dst/'SHA256SUMS').write_text(''.join(hashlib.sha256(p.read_bytes()).hexdigest()+'  '+p.name+'\n' for p in sorted(dst.glob('*.json*'))))
