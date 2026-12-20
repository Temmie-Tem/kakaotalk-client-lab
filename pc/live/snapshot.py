"""Take a stable local summary of an active recording without pausing the sampler."""
from pathlib import Path
from summarize_live import rows
from collections import Counter
import json
import sys
import os

os.umask(0o077)
root=Path(__file__).resolve().parent.parent/'runtime'
run=root/(root/'current').read_text().strip()
data=list(rows(run/'metrics.jsonl'))
base=next(s for s in data if s['event']=='before_launch')
seq=[s for s in data if s['event']=='sample']
if len(sys.argv)>1:
    marker=next(m for m in rows(run/'markers.jsonl') if m.get('marker')==sys.argv[1])
    seq=[s for s in seq if s['t']<=marker['t']]
elapsed=seq[-1]['t']-base['t']
totals={k:seq[-1]['net'][k]-v for k,v in base['net'].items() if k!='CurrEstab'}
last=next(s for s in reversed(seq) if s.get('files'))['files']
details=next((p for s in reversed(seq) for p in s.get('processes',{}).values() if 'Pss' in p),{})
out=run/('summary-%08d.json'%round(elapsed*1000))
with out.open('w') as f:
    json.dump(dict(elapsed=round(elapsed,3),samples=len(seq),totals=totals,
                   tcp_established=seq[-1]['net']['CurrEstab'],latest_files=last,
                   last_detailed_sample=details),f,indent=2)
print(out.name, 'samples',len(seq),'seconds',round(elapsed,2),'DB files',last['db_files'],'DB bytes',last['db_bytes'])
print(totals)
