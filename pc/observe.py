import os, subprocess, time, pathlib, shutil, json
from pathlib import Path
root=Path(os.environ["WINEPREFIX"])/'drive_c'
app=root/'Program Files/Kakao/KakaoTalk'
shutil.copytree('/dist',app,ignore=shutil.ignore_patterns('$PLUGINSDIR'))
def files():
    d={}
    for f in (root/'users').rglob('*'):
        if f.is_symlink() or not f.is_file():continue
        try: d[str(f.relative_to(root))]=f.stat().st_size
        except FileNotFoundError:pass
    return d
def metrics():
    for proc in Path('/proc').glob('[0-9]*'):
        try:
            name=(proc/'comm').read_text().strip()
            if not ('kakao' in name.lower() or 'crashreport' in name.lower()):continue
            s={k:int(v.split()[0]) for k,v in (x.split(':',1) for x in (proc/'status').read_text().splitlines()) if k in ('VmRSS','VmHWM','RssAnon','Threads')}
            s.update({k:int(v.split()[0]) for k,v in (x.split(':',1) for x in (proc/'smaps_rollup').read_text().splitlines()[1:]) if k=='Pss'})
            s['cpu_ticks']=sum(map(int,(proc/'stat').read_text().split()[13:15]))
            print('process',proc.name,name,json.dumps(s))
        except OSError: pass
before=files()
p=subprocess.Popen(['wine','KakaoTalkUI.exe'],cwd=app/'bin')
t0=time.monotonic()
print('launch',p.pid,'ticks_per_s',os.sysconf("SC_CLK_TCK"))
for t in [1,3,6,10,15,20,25,30]:
    time.sleep(max(0,t-(time.monotonic()-t0)))
    print('sample',t,'exit',p.poll())
    metrics()
    if t in (6,15,30) or p.poll()!=None:
        print('files',json.dumps({k:v for k,v in files().items() if 'kakao' in k.lower() and before.get(k)!=v}))
        if p.poll()!=None:break
# No account or pre-existing profile is mounted. Limit inspection to file formats and table names.
import sqlite3
for folder in (root/"users").glob("*/AppData/Local/Kakao/Talk"):
    for f in sorted(folder.rglob("*")):
        if f.suffix.lower() not in (".db",".edb",".sqlite",".sqlite3") or not f.is_file(): continue
        with f.open("rb") as fh:
            plain=fh.read(16)==b"SQLite format 3\x00"
        print("db",str(f.relative_to(folder)),"sqlite_header",plain)
        if plain:
            try:
                db=sqlite3.connect(f.as_uri()+"?mode=ro",uri=True,timeout=1)
                db.execute("PRAGMA query_only=ON")
                print("journal",db.execute("PRAGMA journal_mode").fetchone(), "tables",db.execute("SELECT name FROM sqlite_master WHERE type='table' ORDER BY 1 LIMIT 20").fetchall())
                db.close()
            except sqlite3.Error as exc:
                print("schema_unavailable",str(exc))
print("network",Path("/proc/net/dev").read_text())
subprocess.run(['wineserver','-k'])
