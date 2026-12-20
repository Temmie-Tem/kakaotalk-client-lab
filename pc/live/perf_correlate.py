"""Compare on-CPU and scheduler samples to host-clock GUI markers and interface counters."""
from perf_window import *
from phase import phase,base

def report(d):
    prof=list(read(d/'samples.jsonl'))
    if not prof:
        print('No usable samples'); return
    t0=prof[0][0]; t1=prof[-1][0]
    marks=[m for m in read(root/'markers.jsonl') if t0<=m['t']<=t1]
    result={'first_mono':t0,'last_mono':t1,'all':chains(prof),'marks':marks,'windows':[]}
    intervals=[('initial',t0+1,t0+11)]
    for m in marks:
        intervals.append((m['marker'],m['t']-8,m['t']+2))
    for k,a,b in intervals:
        if a<t0 or b>t1:continue
        s=chains([x for x in prof if a<x[0]<=b])
        io=phase(a-base['t'],b-base['t'])
        io.pop('details',None)
        result['windows'].append({'label':k,'start':a,'end':b,'perf':s,'metrics':io})
    if (d/'summary.json').exists():
        (d/'correlation.json').write_text(json.dumps(result,indent=2))
    for k,g in result['all'].items():
        print(k,g['total'],g['multi'],g['classified'],g['top'][:3])
    for w in result['windows']:
        print(w['label'],w['start'],w['metrics'].get('net'),w['metrics'].get('changes'))
        for k,g in w['perf'].items():print(' ',k,g['total'],g['multi'],g['classified'],g['network'][:2])
if __name__=='__main__':
    report(latest())
