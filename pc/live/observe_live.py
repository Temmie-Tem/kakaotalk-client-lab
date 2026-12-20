"""Aggregate-only monitor inside the lab namespace. No app memory or DB contents."""
import json
import os
from pathlib import Path
import re
import select
import shutil
import subprocess
import sys
import time
from collections import Counter

drive = Path(os.environ.get('WINEPREFIX','/home/lab/prefix'))/'drive_c'
start = time.monotonic()
ticks = os.sysconf('SC_CLK_TCK')


def emit(event, **data):
    print(json.dumps(dict(event=event, t=round(time.monotonic(),4), **data),
                     separators=(',',':')), flush=True)


def traffic():
    fields = next(row.split(':')[1].split() for row in Path('/proc/net/dev').read_text().splitlines()
                  if row.strip().startswith('tap0:'))
    out = dict(zip(('rx','rx_pkts','rx_drop','tx','tx_pkts','tx_drop'),
                   (int(fields[i]) for i in (0,1,3,8,9,11))))
    lines = Path('/proc/net/snmp').read_text().splitlines()
    for names, values in zip(lines[::2],lines[1::2]):
        if names.split()[0] not in ('Tcp:', 'Udp:'):
            continue
        for k, v in zip(names.split()[1:], values.split()[1:]):
            if k in ('ActiveOpens','CurrEstab','InSegs','OutSegs','RetransSegs','InDatagrams',
                     'OutDatagrams','EstabResets','AttemptFails','InErrs','InErrors'):
                out[k] = int(v)
    return out


def read_metrics(path, keys):
    return {k: int(val.split()[0]) for line in path.read_text().splitlines()
            if ':' in line for k, val in [line.split(':',1)] if k in keys}


def mapping_totals(proc):
    # Summarize resident pages by backing class. Never export addresses, strings or paths.
    totals = Counter()
    group = 'anonymous'
    with (proc/'smaps').open(errors='replace') as stream:
        for line in stream:
            if re.match(r'^[0-9a-f]+-',line):
                parts=line.split(maxsplit=5)
                name=parts[5].strip().lower() if len(parts)==6 else ''
                base=os.path.basename(name)
                if not name or name.startswith('['):
                    group='anonymous'
                elif base=='kakaotalkui.exe':
                    group='main_image'
                elif base.startswith('qt6') or '/qt6/' in name:
                    group='qt'
                elif base in ('d3d11.dll','dxgi.dll','wined3d.dll','libvulkan_intel.so','libvulkan_lvp.so','winevulkan.dll'):
                    group=base
                elif any(x in base for x in ('vulkan','d3d','libgl','mesa','libllvm','dxgi','swrast')):
                    group='graphics'
                elif base.endswith(('.db','.edb','-shm','-wal','.sqlite')):
                    group='db_file'
                elif base.endswith(('.ttf','.ttc','.otf')):
                    group='fonts'
                elif base.endswith('.dll') or '/wine/' in name:
                    group='windows_lib'
                else:
                    group='other'
            elif line.startswith('Rss:'):
                totals[group]+=int(line.split()[1])
    return dict(totals)


def app_processes():
    for proc in Path('/proc').glob('[0-9]*'):
        try:
            if (proc/'comm').read_text().strip().lower() in ('kakaotalkui.exe','kakaotalk.exe'):
                yield proc
        except OSError:
            continue


def resources(proc, detail):
    result=read_metrics(proc/'status',{'VmRSS','VmHWM','VmSize','VmSwap','RssAnon','RssFile','RssShmem',
                                        'Threads','voluntary_ctxt_switches','nonvoluntary_ctxt_switches'})
    stat=(proc/'stat').read_text().rsplit(')',1)[1].split()
    result.update(cpu_ticks=int(stat[11])+int(stat[12]),minor_faults=int(stat[7]),major_faults=int(stat[9]))
    try:
        result.update(read_metrics(proc/'io',{'read_bytes','write_bytes','rchar','wchar','syscr','syscw'}))
        result['fds']=len(list((proc/'fd').iterdir()))
        if detail:
            result.update(read_metrics(proc/'smaps_rollup',{'Pss','Private_Clean','Private_Dirty',
                                                           'Pss_Anon','Pss_File','Pss_Shmem'}))
            result['map_rss_kib']=mapping_totals(proc)
    except (OSError, ValueError):
        result['detail_unavailable']=True
    return result


class FileMonitor:
    def __init__(self):
        self.aliases={}
        self.prev={}

    def scan(self):
        snap={}
        cache_count=cache_size=0
        for folder in (drive/'users').glob('*/AppData/Local/Kakao'):
            if folder.is_symlink(): continue
            for parent, dirs, names in os.walk(folder,followlinks=False):
                for name in names:
                    f=Path(parent)/name
                    try:
                        if f.is_symlink(): continue
                        st=f.stat()
                    except OSError: continue
                    match=re.fullmatch(r'(.+\.(?:db|edb|sqlite3?|db3))(-(wal|shm|journal))?',name,re.I)
                    if not match:
                        cache_count+=1
                        cache_size+=st.st_size
                        continue
                    base=str(Path(parent)/match[1])
                    if base not in self.aliases:
                        self.aliases[base]='db%03d'%(len(self.aliases)+1)
                    alias=self.aliases[base]
                    kind={'talksetting.db':'settings','actionlog.edb':'actionlog'}.get(match[1].lower(),'unknown')
                    snap[alias+(match[2] or '')]=(st.st_size,st.st_blocks*512,st.st_mtime_ns,kind)
        delta=[]
        for k,(size,allocated,mtime,kind) in snap.items():
            old=self.prev.get(k)
            if old!=snap[k]:
                delta.append(dict(file=k,kind=kind,change='new' if old is None else 'modified',
                                  size=size,allocated=allocated,delta=size-(old[0] if old else 0)))
        for k in self.prev.keys()-snap.keys():
            delta.append(dict(file=k,kind=self.prev[k][3],change='removed',size=0,delta=-self.prev[k][0]))
        self.prev=snap
        return dict(changes=delta,db_files=len(snap),db_bytes=sum(v[0] for v in snap.values()),
                    other_files=cache_count,other_bytes=cache_size)


def run():
    global start
    if sys.stdin.readline().strip()!='start': return
    private=dict(stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,stdin=subprocess.DEVNULL)
    emit('prefix_setup')
    subprocess.run(['wine','wineboot','-i'],**private,check=True,timeout=75)
    for lib in ('vkd3d','wine/icu'):
        for dll in (Path('/wine/lib')/lib/'x86_64-windows').glob('*.dll'):
            shutil.copy2(dll,drive/'windows/system32'/dll.name)
    app=drive/'Program Files/Kakao/KakaoTalk'
    if not app.exists():
        shutil.copytree('/dist',app,ignore=shutil.ignore_patterns('$PLUGINSDIR'))
    if os.environ.get('LAB_FONTS'):
        fonts=drive/'windows/Fonts'
        fonts.mkdir(parents=True,exist_ok=True)
        for font in Path('/customfonts').glob('NanumGothic*.ttf'):
            shutil.copy2(font,fonts/font.name)
        for pattern in ['dejavu/DejaVuSans*.ttf']:
            for font in Path('/usr/share/fonts/truetype').glob(pattern):
                shutil.copy2(font,fonts/font.name)
        for font in Path('/usr/share/fonts/opentype/noto').glob('NotoSansCJK-*.ttc'):
            shutil.copy2(font,fonts/font.name)
        subst=Path('/tmp/labels.reg')
        lines=['Windows Registry Editor Version 5.00', '', r'[HKEY_CURRENT_USER\Software\Wine\Fonts\Replacements]']
        for name in ('Malgun Gothic','맑은 고딕','Gulim','굴림','Dotum','돋움','Segoe UI','Tahoma','MS Shell Dlg','MS Shell Dlg 2'):
            lines.append(f'"{name}"="NanumGothic"')
        subst.write_text('\r\n'.join(lines)+'\r\n',encoding='utf-16')
        subprocess.run(['wine','regedit','/S',r'Z:\tmp\labels.reg'],check=True,timeout=20,**private)
        subprocess.run(['wineserver','-w'],check=True,timeout=40,**private)
        emit('fonts_ready')
    if os.environ.get('LAB_DXVK'):
        for file in ('d3d11.dll','dxgi.dll'):
            dest=drive/'windows/system32'/file
            if dest.is_symlink() or dest.is_file(): dest.unlink()
            shutil.copy2(Path('/wine/lib/wine/dxvk/x86_64-windows')/file,dest)
        os.environ['WINEDLLOVERRIDES']='dxgi,d3d11=n,b'
        emit('graphics_ready')
    if '--test' in sys.argv:
        import socket
        socket.getaddrinfo('www.kakaocorp.com',443)
        emit('ready',net=traffic())
        subprocess.run(['wineserver','-w'],**private,timeout=30)
        return
    fm=FileMonitor()
    emit('before_launch',net=traffic(),files=fm.scan(),hz=ticks)
    start=time.monotonic()
    launcher=subprocess.Popen(['wine','KakaoTalkUI.exe'],cwd=app/'bin',**private)
    next_sample=start
    last_proc=start
    seq=0
    while True:
        now=time.monotonic()
        if now-start>2700 or select.select([sys.stdin],[],[],0)[0]:
            emit('measurement_stopped')
            break
        try:
            data={'net':traffic()}
            if seq%2==0:
                procs=list(app_processes())
                if procs: last_proc=now
                data['processes']={proc.name:resources(proc,seq%8==0) for proc in procs}
            if seq%4==0:
                data['files']=fm.scan()
            emit('sample',**data)
        except (OSError,StopIteration,ValueError) as err:
            emit('unavailable',reason=type(err).__name__)
        if launcher.poll() is not None and now-last_proc>12:
            emit('app_exited',code=launcher.returncode)
            break
        seq+=1
        next_sample=max(next_sample+0.25,time.monotonic())
        time.sleep(max(0,next_sample-time.monotonic()))
    # Never terminate the application just because observation ended.
    launcher.wait()
    subprocess.run(['wineserver','-w'],**private)


if __name__=='__main__':
    run()
