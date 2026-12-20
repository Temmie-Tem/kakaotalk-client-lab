import json
from pathlib import Path
from collections import defaultdict

evidence = Path(__file__).resolve().parent / 'evidence'
for source in ['offline', 'offline2', 'qt-software']:
    samples = {}
    files = defaultdict(dict)
    for line in (evidence / (source+'.txt')).read_text().splitlines():
        if line.startswith('sample '):
            sec = int(line.split()[1])
        if line.startswith('process ') and 'KakaoTalkUI.exe' in line:
            samples[sec] = json.loads(line.split(' ',3)[3])
        if line.startswith('files '):
            for path, size in json.loads(line.split(' ',1)[1]).items():
                if Path(path).name.startswith(('talkSetting.db','actionLog.edb')):
                    files[sec][Path(path).name] = size
    assert 10 in samples and 30 in samples and 30 in files
    last=samples[30]
    print(source, '30s')
    print('  RSS %.1f MiB, PSS %.1f MiB, %d threads' %
          (last['VmRSS']/1024, last['Pss']/1024, last['Threads']))
    print('  CPU over 10-30s: %.2f%% of one core' %
          ((last['cpu_ticks']-samples[10]['cpu_ticks'])/100/20*100))
    for sec,row in files.items():
        print(' ',sec, 's',sum(row.values()),'bytes',row)
