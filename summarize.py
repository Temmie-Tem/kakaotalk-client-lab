from pathlib import Path
from collections import Counter,defaultdict
import json,subprocess
for name in ('mooo','kakaobridge'):
    root=Path('sources',name)
    sha=Path(f'evidence/{name}.commit').read_text().strip()
    assert subprocess.check_output(['git','rev-parse','HEAD'],cwd=root,text=True).strip()==sha
    assert not subprocess.check_output(['git','status','--porcelain'],cwd=root)
    print(name,sha)
    data=defaultdict(Counter)
    for f in subprocess.check_output(['git','ls-files','*.go'],cwd=root,text=True).splitlines():
        group=f.split('/')[0] if not f.startswith('internal/') else f.split('/')[1]
        if name=='mooo' and group not in ['protocol','client','bridge','continuity']:group='other'
        kind='test' if f.endswith('_test.go') else 'main'
        n=len((root/f).read_bytes().splitlines())
        for k in [group,'total']:
            data[k][kind+'_files']+=1
            data[k][kind+'_lines']+=n
    for k,d in sorted(data.items()): print(k,dict(d))
    outcomes=Counter()
    passing=Counter()
    for row in open(f'evidence/{name}.jsonl'):
        event=json.loads(row)
        action=event['Action']
        if action not in ('pass','skip','fail'):continue
        test=event.get('Test')
        level='package' if not test else 'sub' if '/' in test else 'top'
        outcomes[(level,action)]+=1
        if action=='skip' and test: print('skip',test)
        if level=='top' and action=='pass': passing[event['Package'].split('/')[-1]]+=1
        assert action!='fail',event
    print(outcomes)
    print(passing)
