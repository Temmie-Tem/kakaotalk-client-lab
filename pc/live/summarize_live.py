"""Summarize the current run (or a run directory) using aggregate counters only."""
import json
import sys
from pathlib import Path

def rows(path):
    if path.is_file():
        with path.open() as f:
            for line in f:
                if line.endswith('\n'):
                    yield json.loads(line)


def report(path):
    data=list(rows(path/'metrics.jsonl'))
    base=next(r for r in data if r['event']=='before_launch')
    seq=[r for r in data if r['event']=='sample']
    if not seq:
        return 'No samples'
    t0=base['t']
    last=seq[-1]['t']
    marks=[(t0,'launch')]+[(r['t'],r['marker']) for r in rows(path/'markers.jsonl') if t0<=r['t']<last]
    marks=sorted(marks)+[(last,'end')]
    out=[f"run={path.name}  elapsed={last-t0:.2f}s  samples={len(seq)}  state={(path/'state').read_text().strip()}"]
    out.append('From(s)   Marker          Time(s)   TX bytes/pkts   RX bytes/pkts   RSS peak MiB  CPU%  DB changes')
    for (a,label),(b,_) in zip(marks,marks[1:]):
        period=[r for r in seq if a<r['t']<=b]
        if not period:continue
        begin=next((r for r in reversed(seq) if r['t']<=a),base)
        end=period[-1]
        def delta(k):return end['net'][k]-begin['net'][k]
        files=[c for r in period for c in r.get('files',{}).get('changes',[])]
        procs=[(r['t'],r['processes']) for r in period if r.get('processes')]
        rss=max((sum(v['VmRSS'] for v in table.values()) for t,table in procs),default=0)
        cpu='-'
        if len(procs)>1 and procs[0][1].keys()==procs[-1][1].keys():
            ticks=sum(s['cpu_ticks']-procs[0][1][k]['cpu_ticks'] for k,s in procs[-1][1].items())
            cpu=f"{100*ticks/base['hz']/(procs[-1][0]-procs[0][0]):.2f}"
        tx=f"{delta('tx')}/{delta('tx_pkts')}"
        rx=f"{delta('rx')}/{delta('rx_pkts')}"
        out.append(f"{a-t0:7.2f}   {label:14} {b-a:8.2f} {tx:>15} {rx:>15} {rss/1024:13.1f} {cpu:>6} {len(files):>6}")
        changed=sorted(set(c['file'] for c in files))
        if changed:out.append('          '+' '.join(changed[:20]))
    for row in reversed(seq):
        main=next(iter(row.get('processes',{}).values()),{})
        if 'Pss' in main:
            out.append(f"At {row['t']-t0:.2f}s: main RSS {main['VmRSS']/1024:.1f} MiB, PSS {main['Pss']/1024:.1f} MiB, threads {main['Threads']}")
            out.append('RSS by backing path (MiB): '+', '.join(f'{k} {v/1024:.2f}' for k,v in main.get('map_rss_kib',{}).items()))
            break
    out.append(f"unavailable={sum(r['event']=='unavailable' for r in data)}")
    return '\n'.join(out)

if __name__=='__main__':
    root=Path(__file__).resolve().parents[1]/'runtime'
    path=Path(sys.argv[1]) if len(sys.argv)>1 else root/(root/'current').read_text().strip()
    print(report(path))
