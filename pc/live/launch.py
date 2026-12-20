"""Start a dedicated visible Wine process and a user-mode network with a private profile."""
import datetime
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import select
import subprocess as sp
import sys
import time

os.umask(0o077)
here=Path(__file__).resolve().parent
pc=here.parent
state=Path.home()/'.local/state/kakaotalk-client-lab'
proton=Path.home()/'.local/share/Steam/steamapps/common/Proton - Experimental/files'
runtime=pc/'runtime'
test='--test' in sys.argv
variant='readable' if '--readable' in sys.argv else 'default'
if '--gdi' in sys.argv: variant='gdi'
state.mkdir(mode=0o700,parents=True,exist_ok=True)
runtime.mkdir(mode=0o700,exist_ok=True)
lock=(state/('run.lock' if variant=='default' else variant+'.lock')).open('a')
fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
tag=datetime.datetime.now().strftime('%Y%m%d-%H%M%S')+('-check' if test else '')
run=runtime/tag
run.mkdir(mode=0o700)
profile=state/(('check' if test else 'profile')+('' if variant=='default' else '-'+variant))
profile.mkdir(mode=0o700,exist_ok=True)
if not test and (profile/'prefix').exists():
    raise SystemExit('Existing dedicated profile. Verify it before starting a new measurement.')
(run/'variant').write_text(variant+'\n')
if not test:
    (runtime/('current' if variant=='default' else 'candidate')).write_text(tag+'\n')
else:
    (runtime/'latest-check').write_text(tag+'\n')

def record(status):
    tmp=run/'state.tmp'
    tmp.write_text(status+'\n')
    tmp.replace(run/'state')
    print(status,flush=True)

record('verify')
for line in (pc/'evidence/sha256.txt').read_text().splitlines():
    expected, f=line.split()
    if hashlib.sha256((pc/f).read_bytes()).hexdigest()!=expected:
        raise SystemExit('Package digest mismatch')
for fname in ('KakaoTalk_Setup.exe','extracted/bin/KakaoTalkUI.exe'):
    sp.run([str(pc/'tools/usr/bin/osslsigncode'),'verify','-CAfile','/etc/ssl/certs/ca-certificates.crt',
            '-in',str(pc/fname)],check=True,stdout=sp.DEVNULL,stderr=sp.DEVNULL)
meta=json.loads(sp.check_output(['python3',str(pc/'inspect_package.py')]))
if meta != json.loads((pc/'evidence/metadata.json').read_text()):
    raise SystemExit('Package inventory changed')
display=os.environ['DISPLAY']
if not re.fullmatch(r':\d+(?:\.\d+)?',display): raise ValueError('local display required')
xsock='/tmp/.X11-unix/X'+display[1:].split('.')[0]
auth=Path(os.environ.get('XAUTHORITY',Path.home()/'.Xauthority'))
assert auth.is_file() and Path(xsock).is_socket()
r,w=os.pipe()
args=['bwrap','--unshare-all','--die-with-parent','--new-session','--clearenv','--info-fd',str(w),
      '--symlink','usr/bin','/bin','--symlink','usr/lib','/lib','--symlink','usr/lib64','/lib64',
      '--proc','/proc','--dev','/dev','--tmpfs','/tmp','--tmpfs','/var','--tmpfs','/run',
      '--dir','/tmp/xdg','--dir','/tmp/.X11-unix','--bind',str(profile),'/home/lab','--chdir','/home/lab']
for path in ['/usr','/etc/ld.so.cache','/etc/fonts','/etc/localtime','/etc/ssl/certs',xsock]:
    args+=['--ro-bind',path,path]
for src,dest in [(auth,'/run/Xauthority'),(here/'resolv.conf','/etc/resolv.conf'),(here/'observe_live.py','/observe.py'),
                 (pc/'extracted','/dist'),(proton,'/wine')]:
    args+=['--ro-bind',str(src),dest]
for k,v in dict(PATH='/wine/bin:/usr/bin:/bin',HOME='/home/lab',USER='lab',LANG='ko_KR.UTF-8',WINEDEBUG='-all',
                WINEPREFIX='/home/lab/prefix',DISPLAY=display,XAUTHORITY='/run/Xauthority',XDG_RUNTIME_DIR='/tmp/xdg',
                LIBGL_ALWAYS_SOFTWARE='1',PYTHONDONTWRITEBYTECODE='1').items():
    args+=['--setenv',k,v]
if variant!='default':
    fontdir=pc/'tools/usr/share/fonts/truetype/nanum'
    args+=['--ro-bind',str(fontdir),'/customfonts',
           '--setenv','QT_QPA_PLATFORM','windows:fontengine='+('freetype' if variant=='readable' else 'gdi'),

           '--setenv','XMODIFIERS','@im=fcitx',
           '--setenv','LAB_FONTS','1']
if variant=='readable':
    args+=['--setenv','QT_QUICK_BACKEND','software']
if variant=='gdi':
    node=Path('/dev/dri/renderD128')
    device=Path('/sys/class/drm/renderD128/device').resolve()
    args+=['--dev-bind',str(node),str(node),'--ro-bind',str(device),str(device),
           '--ro-bind','/sys/dev/char','/sys/dev/char','--ro-bind','/sys/class/drm','/sys/class/drm',
           '--unsetenv','LIBGL_ALWAYS_SOFTWARE','--setenv','LAB_DXVK','1',
           '--setenv','QSG_RHI_BACKEND','d3d11','--setenv','DXVK_LOG_LEVEL','none']
args+=['/bin/bash' ,'-ec','chmod 700 /tmp/xdg; exec /usr/bin/python3 -u /observe.py'+(' --test' if test else '')]
record('isolating')
proc=sp.Popen(args,pass_fds=[w],stdin=sp.PIPE,stdout=sp.PIPE,bufsize=0)
os.close(w)
net=None
try:
    data=json.loads(os.read(r,4096));os.close(r)
    r,w=os.pipe()
    net=sp.Popen([str(pc/'tools/usr/bin/slirp4netns'),'-c','--disable-host-loopback','-r',str(w),
                  str(data['child-pid']),'tap0'],pass_fds=[w],stdout=sp.DEVNULL,stderr=sp.DEVNULL,
                 env={'PATH':'/usr/bin:/bin','LD_LIBRARY_PATH':str(pc/'tools/usr/lib/x86_64-linux-gnu')})
    os.close(w)
    if not select.select([r],[],[],10)[0] or not os.read(r,1):
        raise RuntimeError('network could not start')
    os.close(r)
    record('network_ready')
    proc.stdin.write(b'start\n')
    sent=False
    with (run/'metrics.jsonl').open('w',buffering=1) as out:
        while True:
            if not sent and (run/'stop').exists():
                proc.stdin.write(b'stop\n'); sent=True
            if not select.select([proc.stdout],[],[],1)[0]:
                continue
            line=proc.stdout.readline()
            if not line:break
            obj=json.loads(line)
            out.write(line.decode('ascii'))
            if obj['event'] not in ('sample','unavailable'):
                record(obj['event'])
            if obj['event']=='sample' and obj.get('processes') and not (run/'running').exists():
                (run/'running').touch()
                record('running')
    result=proc.wait()
    record('finished' if not result else 'failed')
    sys.exit(result)
finally:
    if net and net.poll() is None:
        net.terminate()
        net.wait()
