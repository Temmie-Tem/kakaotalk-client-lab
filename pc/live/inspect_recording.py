"""Offline metadata report for a single, pinned capture. Do not output endpoints or content."""
from pathlib import Path
import json, struct, hashlib, collections, csv, datetime, os, subprocess
os.umask(0o077)
root=Path(__file__).resolve().parents[1]
run=root/'runtime/20261219-025326'
capture=run/'pcap/20261219-030617'
out=capture/'analysis'
out.mkdir(mode=0o700,exist_ok=True)
raw=(capture/'partial.pcap').read_bytes()
assert hashlib.sha256(raw).hexdigest()=='e587cbe06b4d5d9d1de8feb34d7b9512183b626e4becd79cda3e4a0edebe9a54'
assert struct.unpack('<IHHIIII',raw[:24])==(0xa1b2c3d4,2,4,0,0,262144,1)
tz=datetime.timezone(datetime.timedelta(hours=9))
def stamp(t):
    return datetime.datetime.fromtimestamp(t,tz).isoformat(timespec='microseconds')
def window_bounds(w):
    return tuple(datetime.datetime.fromisoformat(w[key]).replace(tzinfo=tz).timestamp() for key in ('start','end'))
windows=json.loads((capture/'comparison.json').read_text())['windows']
tap=bytes.fromhex('5243511a0bd2')
flows={}
rows=[]
seen={}
pos=24
while pos<len(raw):
    sec,us,size,wire=struct.unpack_from('<IIII',raw,pos)
    pos+=16
    packet=raw[pos:pos+size]
    pos+=size
    assert wire==size==len(packet) and 0<=us<1000000
    assert (packet[:6]==tap) != (packet[6:12]==tap)
    direction='TX' if packet[6:12]==tap else 'RX'
    t=sec+us/1e6
    trial='other'
    for w in windows:
        a,b=window_bounds(w)
        if a<t<=b:
            trial=w['confirmed_direction']
    r=dict(no=len(rows)+1,kst=stamp(t),trial=trial,direction=direction,
           frame_bytes=wire,flow='ARP',flags='',tcp_data_bytes=0,padding_bytes=0,
           tls_sizes_including_header='',n_records=0)
    rows.append(r)
    if packet[12:14]==bytes.fromhex('0806'):continue
    assert packet[12:14]==bytes.fromhex('0800') and packet[14]>>4==4 and packet[23]==6
    assert not int.from_bytes(packet[20:22],'big') & 0x3fff
    start=14+(packet[14]&15)*4
    end=14+int.from_bytes(packet[16:18],'big')
    src,dst,seq=struct.unpack_from('!HHI',packet,start)
    key=tuple(sorted(((packet[26:30],src),(packet[30:34],dst))))
    fid=flows.setdefault(key,'F'+str(len(flows)+1))
    begin=start+(packet[start+12]>>4)*4
    flags=packet[start+13]
    assert start>=34 and start+20<=begin<=end<=size
    assert flags in (0x10,0x11,0x18)
    r.update(flow=fid,flags={0x10:'ACK',0x11:'FIN ACK',0x18:'PSH ACK'}[flags],
             tcp_data_bytes=end-begin,padding_bytes=size-end)
    if begin==end:continue
    # Verify contiguity within each observed direction, ignoring ACK-only probes.
    assert seen.get((fid,direction),seq)==seq
    seen[fid,direction]=(seq+end-begin)%(2**32)
    sizes=[]
    while begin<end:
        assert end-begin>=5
        typ,version,n=struct.unpack_from('!BHH',packet,begin)
        assert (typ,version)==(23,0x0303) and n>0 and begin+5+n<=end
        sizes.append(n+5)
        begin+=n+5
    r.update(tls_sizes_including_header='+'.join(map(str,sizes)),n_records=len(sizes))
assert pos==len(raw)
def describe(part):
    total=collections.Counter()
    for r in part:
        total.update(dict(frames=1,frame_B=r['frame_bytes'],tcp_data_B=r['tcp_data_bytes'],
            tls_records=r['n_records'],data_frames=int(r['n_records']>0),padding_B=r['padding_bytes']))
    return dict(total)
def groups(part):
    return dict(total=describe(part),**{dr:describe([x for x in part if x['direction']==dr]) for dr in ['TX','RX']})
summary={'all':groups(rows),'flows':{},'trials':{}}
for name in list(flows.values())+['ARP']:
    rr=[r for r in rows if r['flow']==name]
    tx=[r for r in rr if r['n_records']]
    summary['flows'][name]=dict(**groups(rr),first_data=tx[0]['kst'] if tx else None,last_data=tx[-1]['kst'] if tx else None)
for w in windows:
    label=w['confirmed_direction']
    selected=[r for r in rows if r['trial']==label]
    g=groups(selected)
    for k in ['TX','RX']:
        assert g[k]['frames']==w['interface'][k.lower()+'_pkts']
        assert g[k]['frame_B']==w['interface'][k.lower()]
    summary['trials'][label]=dict(**g,active_flows=sorted({r['flow'] for r in selected if r['n_records']}))
# Independent libpcap/tcpdump checks. Only counts are collected.
for name,expr,expected in [('tcp','tcp',76),('arp','arp',2),('tcp_data','tcp and (ip[2:2] - ((ip[0] & 15) << 2) - ((tcp[12] & 240) >> 2) > 0)',25),('syn','tcp and tcp[tcpflags] & tcp-syn != 0',0)]:
    result=subprocess.check_output(['/usr/bin/tcpdump','-n','--count','-r',str(capture/'partial.pcap'),expr],text=True,stderr=subprocess.DEVNULL)
    count=int(result.split()[0])
    assert count==expected
    summary.setdefault('tcpdump',{})[name]=count
assert summary['all']['total']['frames']==78 and summary['all']['total']['frame_B']==7537
assert summary['all']['total']['data_frames']==summary['tcpdump']['tcp_data']
with (out/'frames.csv').open('w') as f:
    writer=csv.DictWriter(f,fieldnames=rows[0])
    writer.writeheader()
    writer.writerows(rows)
(out/'traffic.json').write_text(json.dumps(summary,indent=2)+'\n')
print(summary['all'])
print({k:v['total'] for k,v in summary['flows'].items()})
print(summary['trials'])
