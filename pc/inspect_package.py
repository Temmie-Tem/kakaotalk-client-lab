"""Inventory the official distribution, reading its embedded file list as metadata."""
import base64, collections, hashlib, json, sys
from pathlib import Path

home = Path(__file__).resolve().parent
sys.path.insert(0, str(home / 'tools/usr/lib/python3/dist-packages'))
import pefile

package = home / 'extracted'
info = (package / 'version.info').read_text().split('.')[1]
manifest = json.loads(base64.urlsafe_b64decode(info+'==='))
paths = {f.relative_to(package).as_posix(): f for f in package.rglob('*') if f.is_file()}
def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()

def metadata(path):
    pe = pefile.PE(str(path), fast_load=True)
    pe.parse_data_directories(directories=[1,2,13])
    res = {k.decode(): v.decode(errors='replace') for fi in pe.FileInfo for entry in fi
           for table in getattr(entry, 'StringTable', []) for k,v in table.entries.items()
           if k in (b'FileVersion', b'ProductVersion', b'ProductName', b'CompanyName')}
    res['machine'] = pefile.MACHINE_TYPE[pe.FILE_HEADER.Machine]
    res['bytes'] = path.stat().st_size
    res['sha256'] = sha(path)
    res['qt_imports'] = sorted({d.dll.decode() for kind in ('DIRECTORY_ENTRY_IMPORT','DIRECTORY_ENTRY_DELAY_IMPORT')
                                for d in getattr(pe, kind, []) if d.dll.lower().startswith(b'qt')})
    pe.close()
    return res

summary = {}
for k,items in manifest.items():
    summary[k] = dict(total=len(items), matched=sum(x['path'] in paths and sha(paths[x['path']])==x['hash'] for x in items))
groups = collections.Counter()
for path, f in paths.items():
    group = ('UI' if path=='bin/KakaoTalkUI.exe' else 'Qt files' if path.startswith(('bin/Qt6','Qt6/','translations/Qt6/'))
             else 'graphics compilers' if f.name.lower() in ('dxil.dll','dxcompiler.dll','d3dcompiler_47.dll') else 'other')
    groups[group]+=f.stat().st_size
out = {'file_hashes':summary, 'extracted_file_count':len(paths), 'bytes_by_path_group':dict(groups),
       'total_bytes':sum(groups.values()), 'pe':{p.name:metadata(p) for p in
       [home/'KakaoTalk_Setup.exe',paths['bin/KakaoTalkUI.exe'],paths['bin/Qt6Core.dll']]}}
print(json.dumps(out,indent=2))
