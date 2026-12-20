"""One attended, process-scoped performance sample. No heap, user stack bytes or syscall arguments."""
import os, sys, select, json, time, re, subprocess, datetime, fcntl, stat
from pathlib import Path
from collections import Counter
from functools import lru_cache

os.umask(0o077)
LAB=Path(__file__).resolve().parents[1]/'runtime'
RUN='20261219-025326'
PID=58022
SERVICE='kakao-lab-gdi.service'
DURATION=150
PERF=['/usr/bin/perf','record','-B','-N','--no-buildid-mmap','--timestamp','-k','mono',
      '-i','-p',str(PID),'-m','128','--user-callchains','--call-graph','fp,24',
      '-e','cpu-clock/period=1000000/u','-e','context-switches/period=1/',
      '-o','-','--','/usr/bin/sleep',str(DURATION)]
DECODE=['/usr/bin/perf','script','-i','-','--ns','--no-demangle','--no-inline',
        '-F','tid,time,event,ip,sym,dso']
HEAD=re.compile(r'^\s*(\d+)\s+(\d+\.\d+):\s+(.*)$')
FRAME=re.compile(r'^\s*([0-9a-fA-F]+)\s+(.+?)\s+\(([^()]*)\)\s*$')
def check(test,msg):
    if not test: raise SystemExit('중단 · '+msg)
def validate():
    p=Path('/proc')/str(PID)
    check(os.getuid()==os.geteuid()==1000,'일반 터미널에서 sudo를 앞에 붙이지 말고 실행하세요.')
    check((LAB/'current').read_text().strip()==RUN and (LAB/RUN/'state').read_text().strip()=='running'
          and (LAB/RUN/'variant').read_text().strip()=='gdi','측정 세션이 다릅니다.')
    check(p.stat().st_uid==1000 and (p/'comm').read_text().strip()=='KakaoTalkUI.exe'
          and (p/'stat').read_text().rsplit(')',1)[1].split()[19]=='920076'
          and (p/'cgroup').read_text().strip().endswith('/'+SERVICE)
          and os.readlink(p/'ns/net')=='net:[4026533793]','프로세스가 바뀌었습니다.')
    check(subprocess.check_output(['/usr/bin/systemctl','--user','show','-p','InvocationID','--value',SERVICE],text=True).strip()
          =='6d2f8aa9f71640c5900e64548c441939','서비스가 변경됐습니다.')
    check((LAB/RUN).stat().st_uid==1000 and not (LAB/RUN).is_symlink() and stat.S_IMODE((LAB/RUN).stat().st_mode)==0o700,'기록 경로 확인 실패')
    check(time.time()-(LAB/RUN/'metrics.jsonl').stat().st_mtime<5,'기준 측정이 중지됐습니다.')

@lru_cache(maxsize=4096)
def label(sym,dso):
    lib=dso.split('/')[-1].lower()
    if 'kernel' in lib or lib=='[kallsyms]':return ''
    if lib in ('[unknown]','[anon]','unknown','', '//anon'):return '?'
    if lib=='kakaotalkui.exe':return 'KakaoTalkUI'
    if not re.fullmatch(r'[a-z0-9_+.\-]{1,65}\.(?:dll|drv|so(?:\.\d+)*)',lib):
        return 'other'
    if lib.startswith(('libc.','libc-','libpthread','libm.','libglib','libx11','libxcb','libwayland',
                       'libvulkan','libdrm','libstdc++','libgcc','libfreetype','libfontconfig','libharfbuzz',
                       'ntdll','win32u','ws2_32','kernelbase','qt6','wine','libasound','libpulse','libgobject')):
        name=sym.split('+0x')[0].split('@')[0]
        if re.fullmatch('[A-Za-z_][A-Za-z_0-9.]{0,80}',name) and not name.startswith('_Z'):
            return lib+'!'+name
    return lib

def parse(lines,output,folder):
    key=None
    frames=[]
    counts=Counter()
    seen=0
    last_update=0
    def finish():
        nonlocal last_update
        if not key:return
        tid,ts,event=key
        profile=frames or ['?']
        output.write(json.dumps([ts,tid,event,profile],separators=(',',':'))+'\n')
        counts[event]+=1
        if len(profile)>1:counts['multiframe']+=1
        if any(x!='?' for x in profile):counts['named_module']+=1
        if ts-last_update>=1:
            output.flush()
            temp=folder/'progress.tmp'
            temp.write_text(json.dumps(dict(t=ts,counts=counts)))
            temp.replace(folder/'progress.json')
            last_update=ts
    for line in lines:
        m=HEAD.match(line)
        if m:
            finish()
            key=None
            frames=[]
            s=m[3]
            if 'cpu-clock' in s or 'context-switches' in s:
                key=(int(m[1]),float(m[2]),'cpu' if 'cpu-clock' in s else 'switch')
            continue
        if key:
            m=FRAME.match(line)
            if m:
                tag=label(m[2],m[3])
                if tag:frames.append(tag)
            elif line.strip() and seen<5:
                seen+=1
    finish()
    return dict(counts)

def run():
    validate()
    print('확인 완료 · 세 번째 창 KakaoTalkUI.exe · PID',PID,flush=True)
    if sys.argv[1:]==['--check']:return
    check(len(sys.argv)==1 and sys.stdin.isatty(),'직접 연 터미널에서 실행하세요.')
    check('NoNewPrivs:\t0' in Path('/proc/self/status').read_text(),'이 터미널의 sudo 권한이 제한돼 있습니다.')
    parent=LAB/RUN/'performance'
    parent.mkdir(exist_ok=True,mode=0o700)
    check(not parent.is_symlink() and parent.stat().st_uid==1000 and stat.S_IMODE(parent.stat().st_mode)==0o700,'안전한 경로가 아닙니다.')
    lock=(parent/'.lock').open('a')
    fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
    dest=parent/datetime.datetime.now().strftime('%Y%m%d-%H%M%S')
    dest.mkdir(mode=0o700)
    print('150초 CPU 및 스레드 전환 표본 · 사용자 영역 프레임 포인터만 사용 · 자동 종료')
    print('sudo -k --',' '.join(PERF),flush=True)
    env=dict(os.environ,DEBUGINFOD_URLS='',PERF_PAGER='cat',LC_ALL='C',PERF_CONFIG='/dev/null')
    validate()
    rec=subprocess.Popen(['/usr/bin/sudo','-k','--']+PERF,stdout=subprocess.PIPE,cwd='/',env=env)
    dec=subprocess.Popen(DECODE,stdin=rec.stdout,stdout=subprocess.PIPE,env=env,cwd='/',
                         text=True,errors='replace')
    rec.stdout.close()
    with (dest/'samples.jsonl').open('x',buffering=131072) as f:
        counts=parse(dec.stdout,f,dest)
    summary=dict(record_exit=rec.wait(),decoder_exit=dec.wait(),counts=counts,ended=time.monotonic())
    (dest/'summary.json').write_text(json.dumps(summary,indent=2))
    print('결과',summary,flush=True)
    check(summary['record_exit']==0 and summary['decoder_exit']==0 and counts.get('cpu',0)>0,'수집 결과 확인 필요')
if __name__=='__main__':run()
