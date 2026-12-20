"""Static inventory of a pinned, unmodified distribution. No process access."""
from pathlib import Path
import os,sys,json,hashlib,re,collections,subprocess,struct
os.umask(0o077)
pc=Path(__file__).resolve().parents[1]
out=pc/'runtime/20261219-025326/pcap/20261219-030617/analysis'
out.mkdir(mode=0o700,exist_ok=True)
sys.path.insert(0,str(pc/'tools/usr/lib/python3/dist-packages'))
import pefile
expected={'KakaoTalkUI.exe':'9e227efbed7827215564d8a82f59222d7d8eecd9c53ba82ae82d520cafc672bc',
          'Qt6Network.dll':'e5f823b6691507c596a481d3f82df843b4fd8d595e266bd5a996b9444314f094'}
summary={}
calls={'WSASend','WSARecv','send','recv','WSARecvFrom','WSASendTo','recvfrom','sendto','connect','select'}
for file,hash_ in expected.items():
    path=pc/'extracted/bin'/file
    assert hashlib.sha256(path.read_bytes()).hexdigest()==hash_
    pe=pefile.PE(str(path),fast_load=True)
    pe.parse_data_directories(directories=[0,1,2,3,13])
    tables=getattr(pe,'DIRECTORY_ENTRY_IMPORT',[])+getattr(pe,'DIRECTORY_ENTRY_DELAY_IMPORT',[])
    exports=[(s.name or b'').decode(errors='replace') for s in pe.DIRECTORY_ENTRY_EXPORT.symbols]
    imports={d.dll.decode().lower():[(s.name or b'ordinal').decode() for s in d.imports] for d in tables}
    versions=[tb.entries[b'FileVersion'].decode() for fi in pe.FileInfo for entry in fi
              for tb in getattr(entry,'StringTable',[]) if b'FileVersion' in tb.entries]
    target={s.address:s.name.decode() for d in tables if d.dll.lower()==b'ws2_32.dll'
            for s in d.imports if s.name and s.name.decode() in calls}
    results=dict(sha256=hash_,versions=versions,import_tables=len(tables),
        import_entries=sum(len(d.imports) for d in tables),export_entries=len(exports),
        socket_imports=sorted(target.values()),qt_network_imports=imports.get('qt6network.dll',[]),
        chat_qml=[name.split('types_appUI_')[1].split('@@')[0] for name in exports if 'types_appUI_chat' in name],
        qt_socket_exports=[name.split('@@')[0] for name in exports if re.match(r'^\?(read|write)Data@Q(Abstract|Ssl)Socket@@',name)],
        unwind_ranges=len(getattr(pe,'DIRECTORY_ENTRY_EXCEPTION',[])),
        exec_file_sections=[dict(name=s.Name.strip(b'\x00 ').decode() or '(unnamed)',file_bytes=s.SizeOfRawData,
                                entropy=round(s.get_entropy(),3)) for s in pe.sections if s.IMAGE_SCN_MEM_EXECUTE])
    # Only the ordinary import-table call form. A missing reference never rules out runtime dispatch.
    refs=collections.Counter()
    for section in pe.sections:
        if not section.IMAGE_SCN_MEM_EXECUTE: continue
        buf=section.get_data()
        for match in re.finditer(b'\xff\x15',buf):
            offset=match.start()
            if offset+6>len(buf):continue
            slot=pe.OPTIONAL_HEADER.ImageBase+section.VirtualAddress+offset+6+struct.unpack_from('<i',buf,offset+2)[0]
            if slot in target:refs[target[slot]]+=1
    results['possible_normal_import_calls']=dict(refs)
    if file=='Qt6Network.dll':
        # Cross-check matching instructions in the bundled Qt binary with a second decoder.
        disasm=subprocess.Popen(['/usr/bin/objdump','-d','-Mintel','--no-show-raw-insn',str(path)],
                                stdout=subprocess.PIPE,text=True,errors='replace')
        checked=collections.Counter()
        for line in disasm.stdout:
            if 'call' not in line or 'rip' not in line:continue
            m=re.search(r'\bcall\s+QWORD PTR \[rip[^]]*\]\s+# 0x([0-9a-f]+)',line)
            if m and int(m[1],16) in target: checked[target[int(m[1],16)]]+=1
        assert disasm.wait()==0
        results['objdump_confirmed_import_calls']=dict(checked)
        assert checked==refs
    summary[file]=results
    pe.close()
vcpkg=json.loads((pc/'extracted/bin/licenses/qt-corresponding-source/vcpkg.json').read_text())
summary['declared_dependencies']=[d for d in vcpkg['dependencies'] if isinstance(d,dict) and d['name'] in
                                  {'libloco','asio','kakaotalkhttprequest','openssl'}]
(out/'binary.json').write_text(json.dumps(summary,indent=2)+'\n')
for name in expected:
    print(name,{k:v for k,v in summary[name].items() if k not in ('chat_qml','sha256')})
