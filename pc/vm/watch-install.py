"""Log only QEMU lifecycle events and block IO counters. Stops after setup monitoring."""
import json,socket,time,select
from pathlib import Path
vm=Path.home()/'VMs/kakao-win11'
with socket.socket(socket.AF_UNIX) as conn:
    conn.settimeout(8)
    conn.connect(str(vm/'run/control.sock'))
    file=conn.makefile('rb')
    assert json.loads(file.readline())['QMP']
    def call(cmd):
        conn.sendall((json.dumps({'execute':cmd})+'\n').encode())
        while line:=file.readline():
            item=json.loads(line)
            if 'event' in item:
                if item['event'] in ('RESET','SHUTDOWN','STOP','RESUME','BLOCK_IO_ERROR','GUEST_PANICKED'):
                    print(int(time.time()),item['event'],flush=True)
            else:return item['return']
        raise EOFError()
    try:
        call('qmp_capabilities')
        for _ in range(240):
            print(int(time.time()),{b['device']:[s['rd_bytes'],s['wr_bytes']] for b in call('query-blockstats') if b['device'] for s in [b['stats']]},flush=True)
            time.sleep(5)
    except (BrokenPipeError, EOFError, ConnectionResetError):pass
