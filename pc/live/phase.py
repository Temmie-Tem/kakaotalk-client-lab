"""Aggregate samples by process, transport and anonymous file class for relative time windows."""
from collections import Counter
from summarize_live import Path,rows
import sys,json

root=Path(__file__).resolve().parents[1]/'runtime'
folder=root/(root/'current').read_text().strip()
records=list(rows(folder/'metrics.jsonl'))
base=next(o for o in records if o['event']=='before_launch')
samples=[base]+[d for d in records if d['event']=='sample']

def time_s(x):
    return round(x['t']-base['t'],4)

def phase(start=0,until=None):
    if until is None:until=time_s(samples[-1])
    data=[x for x in samples if time_s(x)<=until]
    before=next(d for d in reversed(data) if time_s(d)<=start)
    current=[x for x in data if start<time_s(x)]
    if not current:return {}
    ids={}
    changed=Counter()
    activity=set()
    for x in data:
        for c in x.get('files',{}).get('changes',[]):
            key=c['file']
            category=key.split('-',1)[1] if '-' in key else 'base'
            if time_s(x)>start:
                changed[(category,c['change'])]+=1
                activity.add(key.split('-')[0])
            if c['change']=='removed': ids.pop(key,None)
            else: ids[key]=(category,c['size'])
    stats=Counter()
    for kind,size in ids.values():
        stats[kind]+=1; stats[kind+'_B']+=size
    processes=[(time_s(s),next(iter(s['processes'].values()))) for s in current if s.get('processes')]
    detail=[p for t,p in processes if 'Pss' in p]
    net={k:current[-1]['net'][k]-before['net'][k] for k in ('tx','rx','tx_pkts','rx_pkts','RetransSegs','tx_drop','rx_drop')}
    network_peak=max(o['net']['CurrEstab'] for o in current)
    answer=dict(start=start,end=time_s(current[-1]),samples=len(current),net=net,peak_tcp=network_peak,db=dict(stats),
                db_touched=len(activity),changes={a+'_'+b:v for (a,b),v in changed.items()})
    if len(processes)>1:
        a=processes[0][1]; b=processes[-1][1]
        answer.update(rss_mib=round(b['VmRSS']/1024,2),rss_peak_mib=round(max(p['VmRSS'] for t,p in processes)/1024,2),
                      cpu_pct=round(100*(b['cpu_ticks']-a['cpu_ticks'])/(base['hz']*(processes[-1][0]-processes[0][0])),2),
                      threads=b['Threads'],max_threads=max(p['Threads'] for _,p in processes),
                      proc_io_delta={k:b[k]-a[k] for k in ('read_bytes','write_bytes','syscr','syscw','minor_faults','major_faults') if k in a and k in b})
    if detail:answer['details']=detail[-1]
    return answer

if __name__=='__main__':
    print(json.dumps(phase(*map(float,sys.argv[1:])),indent=2))
