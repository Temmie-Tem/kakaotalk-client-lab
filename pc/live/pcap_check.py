"""Compare aggregate interface counters with record timestamps and lengths. No frame contents."""
import datetime
import json
import os
from pathlib import Path
import struct
import time
from collections import Counter
from phase import samples, folder, rows
from capture_gdi_once import summarize, RUN

assert folder.name==RUN
os.umask(0o077)
directory=folder/'pcap/20261219-030617'
path=next(directory.glob('*.p*'))
info=summarize(path)
assert info and info['count']
offset=time.time()-time.monotonic()
lengths=[]
with path.open('rb') as f:
    header=f.read(24)
    endian='<' if header[:4]==bytes.fromhex('d4c3b2a1') else '>'
    for _ in range(info['count']):
        sec,usec,cap,wire=struct.unpack(endian+'IIII',f.read(16))
        lengths.append((sec+usec/1e6,wire))
        f.seek(cap,1)
def clock(ts):
    return datetime.datetime.fromtimestamp(ts).isoformat(timespec='milliseconds')
def window(a,b):
    start=next(x for x in reversed(samples) if x['t']+offset<=a)
    end=next(x for x in reversed(samples) if x['t']+offset<=b)
    t1,t2=start['t']+offset,end['t']+offset
    lens=[size for t,size in lengths if t1<t<=t2]
    delta={k:end['net'][k]-start['net'][k] for k in ('tx','rx','tx_pkts','rx_pkts')}
    wal=Counter()
    for x in samples:
        if t1<x['t']+offset<=t2:
            for change in x.get('files',{}).get('changes',[]):
                if change['file'].endswith('-wal'):wal[change['file']]+=change['delta']
    return dict(start=clock(t1),end=clock(t2),pcap_frames=len(lens),pcap_bytes=sum(lens),interface=delta,
                match=(len(lens)==delta['tx_pkts']+delta['rx_pkts'] and sum(lens)==delta['rx']+delta['tx']),
                wal_bytes=dict(wal),wal_total=sum(wal.values()))
result={'first_local':clock(info['first']),'last_local':clock(info['last']),'file':path.name,**info,'windows':[]}
directions={10007.6159:'B_to_PC',10039.1787:'PC_to_B'}
for m in rows(folder/'markers.jsonl'):
    t=m['t']+offset
    if m['t'] in directions and info['first']<=t and t+2<samples[-1]['t']+offset:
        result['windows'].append(dict(marker=m['marker'],confirmed_direction=directions[m['t']],marked_at=clock(t),**window(t-8,t+2)))
result['comparison_method']='user-confirmed direction, from 8 seconds before through 2 seconds after each mark, aligned to interface sampling'
print(json.dumps(result,ensure_ascii=False,indent=2))
if path.suffix=='.pcap' and not (directory/'comparison.json').exists():
    (directory/'comparison.json').write_text(json.dumps(result,ensure_ascii=False,indent=2)+'\n')
