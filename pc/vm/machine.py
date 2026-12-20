"""Single-user QEMU machine. Only fixed regular files on the Ubuntu filesystem."""
import fcntl, json, os, shutil, socket, subprocess as sp, sys, time, uuid
from pathlib import Path
os.umask(0o077)
vm=Path.home()/'VMs'/'kakao-win11'
os.chdir(vm)
assert vm==vm.resolve() and vm.stat().st_dev==Path.home().stat().st_dev
for d in ['run','tpm','logs','media']:
    path=Path(d)
    path.mkdir(mode=0o700,exist_ok=True)
    assert path.resolve()==vm/path and path.stat().st_dev==vm.stat().st_dev
mode=sys.argv[1] if len(sys.argv)>1 else 'start'
qmp=vm/'run/control.sock'
screen=vm/'run/display.sock'
def query(method,params=None):
    with socket.socket(socket.AF_UNIX) as sock:
        sock.settimeout(6)
        sock.connect(str(qmp))
        stream=sock.makefile('rb')
        assert 'QMP' in json.loads(stream.readline())
        for name,args in [('qmp_capabilities',{}),(method,params or {})]:
            sock.sendall((json.dumps({'execute':name,'arguments':args})+'\n').encode())
            while True:
                msg=json.loads(stream.readline())
                if 'event' not in msg:break
            if 'error' in msg:raise RuntimeError(msg['error'])
        return msg['return']
def report():
    paths=[x['inserted']['file'] for x in query('query-block') if 'inserted' in x]
    devices=[{'file':p,'kind':'regular' if Path(p).is_file() else 'other'} for p in paths]
    assert all(x['kind']=='regular' for x in devices)
    print(json.dumps(dict(state=query('query-status')['status'],kvm=query('query-kvm'),cpus=len(query('query-cpus-fast')),ram=query('query-memory-size-summary')['base-memory'],tpm=query('query-tpm'),block=devices),indent=2))
if mode=='io':
    print(json.dumps({x['device']: {k:x['stats'][k] for k in ('rd_bytes','wr_bytes')} for x in query('query-blockstats') if x['device']},indent=2))
    sys.exit()
if mode=='status':
    report()
    sys.exit()
if mode=='viewer':
    assert screen.is_socket()
    os.execlp('remote-viewer','remote-viewer','--title=Windows 11 Pro · KVM','spice+unix://'+str(screen))
if mode not in ('check','install','start'):raise SystemExit('use check, install, start, status, viewer')
lock=open('run/lock','a')
fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
def safe(name):
    f=vm/name
    if f.resolve()!=f or not f.is_file() or f.stat().st_dev!=vm.stat().st_dev or f.stat().st_nlink!=1:
        raise RuntimeError('not a dedicated local file: '+name)
    return str(f)
disk=safe('win11.qcow2')
def imginfo():
    return json.loads(sp.check_output(['qemu-img','info','-f','qcow2','--output=json',disk]))
info=imginfo()
assert 'backing-filename' not in info and info['virtual-size']==80*1024**3 and not info['format-specific']['data'].get('data-file')
if mode=='install':
    if info['actual-size']>1048576:raise SystemExit('Disk already in use. Use start only.')
    regions=json.loads(sp.check_output(['qemu-img','map','--output=json','-f','qcow2',disk]))
    if not all(r.get('zero') and not r.get('data') for r in regions):
        raise SystemExit('Refusing to boot installer against nonblank disk.')
    iso=safe('media/win11-pro.iso')
    assert Path('media/verified').read_text().strip()==str(os.stat(iso).st_size)
if mode=='start' and info['actual-size']<1048576:raise SystemExit('Windows is not installed yet.')
if not Path('uefi.fd').exists():
    with open('uefi.fd','xb') as w,open('/usr/share/OVMF/OVMF_VARS_4M.ms.fd','rb') as f:shutil.copyfileobj(f,w)
if not Path('id').exists():Path('id').write_text(str(uuid.uuid4()))
machine_id=str(uuid.UUID(Path('id').read_text()))
ctrl=vm/'run/tpm.sock'
for s in [ctrl,screen,qmp]:
    if s.is_socket():s.unlink()
cmd=['qemu-system-x86_64','-nodefaults','-no-user-config','-name','Windows 11 Pro','-uuid',machine_id,
     '-machine','q35,accel=kvm,smm=on,vmport=off','-cpu','host,hv_relaxed,hv_vapic,hv_spinlocks=0x1fff,hv_time',
     '-smp','6,sockets=1,cores=6,threads=1','-m','6144M','-rtc','base=localtime,clock=host',
     '-global','driver=cfi.pflash01,property=secure,value=on',
     '-drive','if=pflash,unit=0,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.ms.fd',
     '-drive','if=pflash,unit=1,format=raw,file='+safe('uefi.fd'),
     '-chardev','socket,id=chrtpm,path='+str(ctrl),'-tpmdev','emulator,id=tpm0,chardev=chrtpm','-device','tpm-crb,tpmdev=tpm0',
     '-device','VGA,vgamem_mb=32','-display','none','-spice','unix=on,addr='+str(screen)+',disable-ticketing=on,disable-copy-paste=on,disable-agent-file-xfer=on',
     '-device','qemu-xhci,id=usb','-device','usb-tablet,bus=usb.0','-device','usb-kbd,bus=usb.0',
     '-netdev','user,id=nat,ipv6=off','-device','e1000e,netdev=nat,mac=52:54:00:ad:81:14,romfile=',
     '-drive','if=none,id=system,file='+disk+',format=qcow2,discard=unmap,detect-zeroes=unmap',
     '-device','ide-hd,drive=system,bus=ide.0,rotation_rate=1,serial=LABWIN11',
     '-qmp','unix:'+str(qmp)+',server=on,wait=off','-monitor','none','-serial','none','-parallel','none']
if mode=='install':
    cmd+=['-drive','if=none,media=cdrom,format=raw,readonly=on,id=dvd,file='+iso,
          '-device','ide-cd,bus=ide.1,drive=dvd,id=cdrom','-boot','order=c,once=d,menu=on']
else:cmd+=['-boot','order=c,menu=on']
if mode=='check':cmd+=['-S']
if Path('media/lab.iso').is_file() and mode!='check':
    cmd+=['-drive','if=none,media=cdrom,format=raw,readonly=on,id=lab,file='+safe('media/lab.iso'),'-device','ide-cd,bus=ide.2,drive=lab']
tpm=sp.Popen(['swtpm','socket','--tpm2','--tpmstate','dir='+str(vm/'tpm'),'--ctrl','type=unixio,path='+str(ctrl)+',mode=0600','--terminate'])
try:
    for _ in range(60):
        if ctrl.is_socket():break
        time.sleep(.05)
    assert ctrl.is_socket() and tpm.poll() is None
    q=sp.Popen(cmd)
    if mode=='check':
        try:
            for _ in range(100):
                if qmp.is_socket() or q.poll()!=None:break
                time.sleep(.05)
            report()
            if '--test-viewer' in sys.argv:
                app=sp.Popen(['remote-viewer','--title=KVM Test','spice+unix://'+str(screen)])
                try:
                    for _ in range(40):
                        state=query('query-spice')
                        if state.get('channels'):break
                        if app.poll()!=None:raise RuntimeError('viewer exited')
                        time.sleep(.2)
                    print('SPICE channels',len(state.get('channels',[])))
                    assert state.get('channels')
                finally:
                    app.terminate()
                    app.wait(timeout=4)
            query('quit')
        finally:
            if q.poll() is None:
                try:q.wait(timeout=4)
                except sp.TimeoutExpired:q.terminate()
    sys.exit(q.wait())
finally:
    if tpm.poll() is None:tpm.terminate()
    tpm.wait()
