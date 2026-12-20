"""One attended 3-minute pcap of the already-running third Wine lab. Run as the desktop user."""
import datetime as dt
import hashlib
import json
import os
from pathlib import Path
import stat
import struct
import subprocess
import sys
import time

LAB=Path(__file__).resolve().parents[1]/'runtime'
RUN='20261219-025326'
PID=57688
NET='net:[4026533793]'
UNIT='kakao-lab-gdi.service'
INVOCATION='6d2f8aa9f71640c5900e64548c441939'
LIMIT=4096
DURATION=180

def check(ok, msg):
    if not ok:
        raise SystemExit('중단 · '+msg)

def target():
    check(os.getuid()==os.geteuid()==1000, 'sudo를 앞에 붙이지 말고 일반 사용자로 실행하세요.')
    check((LAB/'current').read_text().strip()==RUN and (LAB/RUN/'state').read_text().strip()=='running'
          and (LAB/RUN/'variant').read_text().strip()=='gdi','현재 측정 대상이 달라졌습니다.')
    info=subprocess.check_output(['/usr/bin/systemctl','--user','show',UNIT,'-p','InvocationID','-p','ActiveState','-p','MainPID'], text=True)
    check(set(info.splitlines())=={'MainPID=57674','ActiveState=active','InvocationID='+INVOCATION},'실험 서비스 변경')
    root=Path('/proc')/str(PID)
    check(root.stat().st_uid==1000 and (root/'comm').read_text().strip()=='bwrap'
          and (root/'stat').read_text().rsplit(')',1)[1].split()[19]=='919395'
          and (root/'cgroup').read_text().strip().endswith('/'+UNIT),'실험 프로세스 변경')
    fd=os.open(root/'ns/net',os.O_RDONLY|os.O_CLOEXEC)
    pin=f'/proc/{os.getpid()}/fd/{fd}'
    check(os.readlink(pin)==NET and os.readlink('/proc/self/ns/net')!=NET and
          os.readlink(root/'ns/net')==NET,'전용 네트워크 식별 실패')
    names={r.split(':',1)[0].strip() for r in (root/'net/dev').read_text().splitlines()[2:]}
    check(names=={'tap0','lo'},'네트워크 장치 구성이 달라졌습니다.')
    check(all(d.is_dir() and not d.is_symlink() and d.stat().st_uid==1000 and
              stat.S_IMODE(d.stat().st_mode)==0o700 for d in [LAB,LAB/RUN]),'비공개 폴더 확인 실패')
    return fd,pin

def summarize(file):
    # Only parse capture timestamps and lengths, never packet contents.
    n=0
    wire=0
    truncated=0
    first=last=None
    with file.open('rb') as f:
        hdr=f.read(24)
        if len(hdr)!=24: return None
        order={bytes.fromhex('d4c3b2a1'):'<',bytes.fromhex('a1b2c3d4'):'>'}.get(hdr[:4])
        if not order: return None
        maj,minor,_,_,snap,link=struct.unpack(order+'HHIIII',hdr[4:])
        if (maj,minor,link)!=(2,4,1) or not 1<=snap<=262144: return None
        size=os.fstat(f.fileno()).st_size
        while f.tell()<size:
            rec=f.read(16)
            if len(rec)!=16:return None
            sec,us,saved,orig=struct.unpack(order+'IIII',rec)
            if saved>snap or saved>orig or f.tell()+saved>size or us>=1000000:return None
            n+=1
            wire+=orig
            truncated+=int(saved!=orig)
            if first is None:first=sec+us/1e6
            last=sec+us/1e6
            f.seek(saved,1)
    return dict(count=n,wire_bytes=wire,truncated=truncated,first=first,last=last)

def main():
    os.umask(0o077)
    fd,pin=target()
    print('대상 확인 · 세 번째 카카오톡 전용 tap0 · 180초 후 종료 요청 또는 4,096패킷 · 무차별 모드 사용 안 함')
    if sys.argv[1:]==['--check']: return
    check(len(sys.argv)==1 and sys.stdin.isatty(),'일반 터미널에서 직접 실행하세요.')
    check('NoNewPrivs:\t0' in Path('/proc/self/status').read_text(),'이 터미널에서는 sudo를 쓸 수 없습니다.')
    folder=LAB/RUN/'pcap'
    folder.mkdir(mode=0o700,exist_ok=True)
    check(not folder.is_symlink() and folder.stat().st_uid==1000 and stat.S_IMODE(folder.stat().st_mode)==0o700,'저장 폴더 확인 실패')
    import fcntl
    lock=(folder/'.lock').open('a')
    fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
    dst=folder/dt.datetime.now().strftime('%Y%m%d-%H%M%S')
    dst.mkdir(mode=0o700)
    part=dst/'tap0.part'
    cmd=['/usr/bin/sudo','-k','--','/usr/bin/nsenter','--net='+pin,'--',
         '/usr/bin/timeout','-s','TERM','-k','5s',str(DURATION)+'s',
         '/usr/bin/tcpdump','-Z',os.environ.get('SUDO_USER') or os.environ.get('USER','nobody'),'-p','-n','-i','tap0','-s','0','-c',str(LIMIT),'-U','-w','-']
    print('전용망의 모든 트래픽을 원본으로 로컬에 저장합니다. 로그인이나 민감한 작업은 피하세요.')
    print('시스템 설정 변경 없음 · Ctrl+C로 조기 종료 가능')
    print(' '.join(cmd),flush=True)
    rc=None
    with part.open('xb') as f:
        child=subprocess.Popen(cmd,stdout=f)
        try:
            rc=child.wait()
        except KeyboardInterrupt:
            rc=child.wait(timeout=DURATION+10)
    meta=summarize(part)
    check(meta is not None,'정상 PCAP을 확인하지 못했습니다. 이 터미널의 오류만 확인하세요.')
    complete=rc in (0,124) and 0<meta['count']<=LIMIT and meta['truncated']==0
    out=dst/('tap0.pcap' if complete else 'partial.pcap')
    part.rename(out)
    with out.open('rb') as f:
        meta.update(sha256=hashlib.file_digest(f,'sha256').hexdigest(),exit_code=rc,
                    finished_monotonic=time.monotonic(),complete=complete,run=RUN,interface='tap0')
    (dst/'summary.json').write_text(json.dumps(meta,indent=2))
    print('완료' if complete else '부분 기록',meta['count'],'패킷',out)
    os.close(fd)

if __name__=='__main__':main()
