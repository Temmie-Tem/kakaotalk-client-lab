"""Work with sanitized, sampled call stacks only. Time uses Linux CLOCK_MONOTONIC."""
import json, os, sys, datetime, time
from pathlib import Path
from collections import Counter
os.umask(0o077)
root=Path(__file__).resolve().parents[1]/'runtime/20261219-025326'
def latest():
    return sorted((root/'performance').glob('20*'))[-1]
def classify(label):
    name=label.lower()
    if '!' in name:
        fn=name.split('!',1)[1].lstrip('_').removeprefix('gi___').removeprefix('libc_')
        if fn in ('send','recv','sendto','recvfrom','sendmsg','recvmsg','sendmmsg','recvmmsg','socket','connect','wsasend','wsarecv'):
            return 'socket'
        if any(fn.startswith(c) for c in ('poll','epoll','select','ppoll','pselect','futex','nanosleep')):
            return 'wait'
    if name.startswith(('qt6network','ws2_32','winhttp','wininet','wsock32','qschannelbackend','libssl.')):return 'net_lib'
    if name.startswith(('libvulkan','libdrm','libegl','libgl','libx11','libxcb','dxgi','d3d','libwayland','winevulkan','winex11','qt6quick','qt6gui','libfreetype')):return 'display'
    if name.startswith(('libsqlite','sqlcipher')): return 'database'
    if label=='KakaoTalkUI':return 'app'
    if label=='?':return 'unknown'
    return 'misc'
def read(path):
    with path.open() as f:
        for l in f:
            if l.endswith('\n'): yield json.loads(l)
def transport_kind(stack):
    labels={classify(f) for f in stack}
    if not labels.intersection({'socket','net_lib'}): return None
    if any('getaddrinfo' in f or '__res_context_' in f for f in stack):return 'resolver'
    if 'socket' in labels and any(f.startswith(('libxcb.','libx11.')) for f in stack):return 'x11_socket'
    return 'other_socket_or_library'

def chains(window):
    result={}
    for k in ('cpu','switch'):
        sub=[row for row in window if row[2]==k]
        c=Counter(tag for _,_,_,stack in sub for tag in set(map(classify,stack)))
        net=[row for row in sub if any(classify(f) in ('socket','net_lib') for f in row[3])]
        result[k]=dict(total=len(sub),multi=sum(len(row[3])>1 for row in sub),
                       classified=dict(c),threads=len({row[1] for row in sub}),
                       top=Counter(' ← '.join(row[3][:6]) for row in sub).most_common(6),
                       network_context=dict(Counter(transport_kind(row[3]) for row in net)),
                       network=Counter(' ← '.join(row[3][:12]) for row in net).most_common(6))
    return result
if __name__=='__main__':
    d=latest()
    rows=list(read(d/'samples.jsonl'))
    if rows:
        print('t',rows[0][0],rows[-1][0], 'now',time.monotonic())
        print('markers',[x for x in read(root/'markers.jsonl') if x['t']>=rows[0][0]])
        print(json.dumps(chains(rows[-7500:]),ensure_ascii=False)[:1450])
